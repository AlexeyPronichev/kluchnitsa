//! Данные для вкладки «Главная»: профили, «Требует внимания», общие пароли,
//! недавние изменения и поиск по всей базе.

use slint::{ComponentHandle, SharedString};

use crate::model::{Account, CategoryKind, Vault};
use crate::view::{chip_for, fg, bg, model};
use crate::{search, totp, util, App, AppWindow, AttentionItem, HomeData, PersonTile, RecentItem, SearchResult, SharedProgress, TileRow};

/// Через сколько лет пароль считаем «давно не менялся».
const STALE_YEARS: i64 = 3;
const MAX_RESULTS: usize = 30;
const TILES_PER_ROW: usize = 4;

pub fn refresh(app: &App, ui: &AppWindow) {
    let home = ui.global::<HomeData>();
    let v = &app.vault;
    home.set_people_rows(people_rows(v));
    home.set_attention(model(attention(v)));
    home.set_shared(model(shared_progress(v)));
    home.set_recent(model(recent(v)));
    home.set_hints(model(hints(v).into_iter().map(SharedString::from).collect()));
    refresh_results(app, ui);
}

pub fn refresh_results(app: &App, ui: &AppWindow) {
    let home = ui.global::<HomeData>();
    let (items, line) = results(app);
    home.set_results(model(items));
    home.set_result_line(line.into());
}

fn sorted_by_service<'a>(mut accounts: Vec<&'a Account>) -> Vec<&'a Account> {
    accounts.sort_by_key(|a| a.service.to_lowercase());
    accounts
}

fn people_rows(v: &Vault) -> slint::ModelRc<TileRow> {
    let mut tiles: Vec<PersonTile> = v
        .people
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let accs: Vec<&Account> = v.accounts.iter().filter(|a| a.person_id == p.id).collect();
            let keys = accs.iter().filter(|a| a.is_key()).count();
            let count = util::count_records(accs.len() - keys, keys);
            let last = accs
                .iter()
                .filter_map(|a| util::parse_time(&a.updated).map(|t| (t, a.updated.clone())))
                .max_by_key(|(t, _)| *t)
                .map(|(_, s)| s);
            let line = match last {
                _ if accs.is_empty() => "Пока нет аккаунтов".to_string(),
                Some(l) => format!("{count} · изменения {}", util::short_date(&l)),
                None => count,
            };
            PersonTile {
                id: p.id as i32,
                name: p.name.clone().into(),
                initial: util::initial(&p.name).into(),
                line: line.into(),
                fg: fg(p.color),
                bg: bg(p.color),
                add: false,
                filler: false,
                me: i == 0,
            }
        })
        .collect();
    tiles.push(PersonTile {
        name: "Добавить профиль".into(),
        line: "Для работы или члена семьи".into(),
        add: true,
        ..Default::default()
    });
    let rows: Vec<TileRow> = tiles
        .chunks(TILES_PER_ROW)
        .map(|chunk| {
            let mut items = chunk.to_vec();
            while items.len() < TILES_PER_ROW {
                items.push(PersonTile { filler: true, ..Default::default() });
            }
            TileRow { items: model(items) }
        })
        .collect();
    model(rows)
}

fn attention(v: &Vault) -> Vec<AttentionItem> {
    let mut out = Vec::new();
    let first = v.people.first().map(|p| p.id);
    let suffix = |pid: u64| {
        if Some(pid) == first {
            String::new()
        } else {
            v.person(pid).map(|p| format!(" ({})", p.name)).unwrap_or_default()
        }
    };
    let shared_cats: Vec<_> = v.categories.iter().filter(|c| c.kind == CategoryKind::Shared).collect();
    let item = |title: String, sub: String, warn: bool, person: u64, category: u64, account: u64| AttentionItem {
        title: title.into(),
        sub: sub.into(),
        warn,
        person_id: person as i32,
        category_id: category as i32,
        account_id: account as i32,
    };

    // Старые версии общих паролей и незаданные общие пароли.
    for p in &v.people {
        for c in &shared_cats {
            let accs = sorted_by_service(v.accounts.iter().filter(|a| a.person_id == p.id && a.category_id == c.id && !a.is_key()).collect());
            let latest = v.latest_version(p.id, c.id);
            let old: Vec<&Account> = accs.iter().copied().filter(|a| v.is_old(a)).collect();
            if let (Some(latest), Some(first_old)) = (latest, old.first()) {
                let names: Vec<String> = old.iter().map(|a| a.service.clone()).collect();
                let since = v
                    .shared_version(p.id, c.id, latest)
                    .and_then(|x| util::parse_time(&x.created).map(|_| util::short_date(&x.created)));
                out.push(item(
                    format!("{}{} на старом пароле «{}»", util::join_names(&names), suffix(p.id), c.name),
                    match since {
                        Some(d) => format!("Новая версия v{latest} есть с {d}"),
                        None => format!("Новая версия v{latest} уже есть"),
                    },
                    true,
                    p.id,
                    c.id,
                    first_old.id,
                ));
            }
            if latest.is_none() && !accs.is_empty() {
                let n = accs.len();
                out.push(item(
                    format!("«{}»{}: общий пароль не задан", c.name, suffix(p.id)),
                    format!("{n} {} без пароля. Задай его на карточке «{}» в хранилище", util::plural(n, "аккаунт", "аккаунта", "аккаунтов"), c.name),
                    true,
                    p.id,
                    c.id,
                    accs[0].id,
                ));
            }
        }
    }

    // Кончаются резервные коды.
    for a in &v.accounts {
        let total = a.backup_codes.len();
        if total == 0 {
            continue;
        }
        let left = a.backup_codes.iter().filter(|c| !c.used).count();
        if left > 2 {
            continue;
        }
        let title = match left {
            0 => format!("У {}{} не осталось резервных кодов", a.service, suffix(a.person_id)),
            1 => format!("У {}{} остался 1 резервный код", a.service, suffix(a.person_id)),
            n => format!("У {}{} осталось {n} {}", a.service, suffix(a.person_id), util::plural(n, "резервный код", "резервных кода", "резервных кодов")),
        };
        out.push(item(title, "Получи новые на сайте и вставь списком в карточку".into(), true, a.person_id, 0, a.id));
    }

    // Давно не менявшиеся общие пароли (по дате текущей версии).
    for p in &v.people {
        for c in &shared_cats {
            let Some(latest) = v.latest_version(p.id, c.id) else { continue };
            let Some(years) = v.shared_version(p.id, c.id, latest).and_then(|x| util::years_since(&x.created)) else { continue };
            if years < STALE_YEARS {
                continue;
            }
            let on_latest = sorted_by_service(
                v.accounts
                    .iter()
                    .filter(|a| a.person_id == p.id && a.category_id == c.id && v.account_version(a) == Some(latest))
                    .collect(),
            );
            let Some(first_acc) = on_latest.first() else { continue };
            let names: Vec<String> = on_latest.iter().map(|a| a.service.clone()).collect();
            let y = years as usize;
            out.push(item(
                format!("{}{}", util::join_names(&names), suffix(p.id)),
                format!("Общий пароль «{}» не менялся {y} {}", c.name, util::plural(y, "год", "года", "лет")),
                false,
                p.id,
                c.id,
                first_acc.id,
            ));
        }
    }

    // Давно не менявшиеся свои пароли: одной строкой на профиль.
    for p in &v.people {
        let stale: Vec<(&Account, i64)> = sorted_by_service(
            v.accounts
                .iter()
                .filter(|a| a.person_id == p.id && !v.is_shared_category(a.category_id))
                .collect(),
        )
        .into_iter()
        .filter_map(|a| util::years_since(&v.password_since(a)).filter(|y| *y >= STALE_YEARS).map(|y| (a, y)))
        .collect();
        let Some((first_acc, _)) = stale.first() else { continue };
        let names: Vec<String> = stale.iter().map(|(a, _)| a.service.clone()).collect();
        let max = stale.iter().map(|(_, y)| *y).max().unwrap_or(STALE_YEARS) as usize;
        let sub = if stale.len() == 1 {
            format!("Пароль не менялся {max} {}", util::plural(max, "год", "года", "лет"))
        } else {
            format!("Пароли не менялись больше {STALE_YEARS} лет")
        };
        out.push(item(format!("{}{}", util::join_names(&names), suffix(p.id)), sub, false, p.id, 0, first_acc.id));
    }

    out.truncate(8);
    out
}

fn shared_progress(v: &Vault) -> Vec<SharedProgress> {
    let mut out = Vec::new();
    for p in &v.people {
        for c in v.categories.iter().filter(|c| c.kind == CategoryKind::Shared) {
            let Some(latest) = v.latest_version(p.id, c.id) else { continue };
            let accs: Vec<&Account> = v.accounts.iter().filter(|a| a.person_id == p.id && a.category_id == c.id && !a.is_key()).collect();
            let total = accs.len();
            let ok = accs.iter().filter(|a| v.account_version(a) == Some(latest)).count();
            let line = if total == 0 {
                "пока без аккаунтов".to_string()
            } else if ok == total {
                format!("все {total}")
            } else {
                format!("{ok} из {total} перешли")
            };
            out.push(SharedProgress {
                title: format!("{} · {}", c.name, p.name).into(),
                ver: format!("v{latest}").into(),
                line: line.into(),
                ratio: if total == 0 { 1.0 } else { ok as f32 / total as f32 },
                complete: ok == total,
                person_id: p.id as i32,
                category_id: c.id as i32,
            });
        }
    }
    out
}

fn recent(v: &Vault) -> Vec<RecentItem> {
    let mut accs: Vec<(&Account, chrono::DateTime<chrono::Local>)> =
        v.accounts.iter().filter_map(|a| util::parse_time(&a.updated).map(|t| (a, t))).collect();
    accs.sort_by(|x, y| y.1.cmp(&x.1));
    accs.into_iter()
        .take(4)
        .map(|(a, _)| RecentItem {
            title: format!("{} · {}", a.service, v.person(a.person_id).map(|p| p.name.as_str()).unwrap_or("")).into(),
            date: util::short_date(&a.updated).into(),
            person_id: a.person_id as i32,
            account_id: a.id as i32,
        })
        .collect()
}

/// Подсказки под строкой поиска, из настоящих записей базы.
fn hints(v: &Vault) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in v.people.iter().skip(1) {
        if let Some(a) = v.accounts.iter().find(|a| a.person_id == p.id) {
            out.push(format!("{} {}", a.service.to_lowercase(), p.name.to_lowercase()));
            break;
        }
    }
    let mut accs: Vec<&Account> = v.accounts.iter().collect();
    accs.sort_by(|x, y| y.updated.cmp(&x.updated));
    for a in accs {
        let h = a.service.to_lowercase();
        if out.len() >= 4 {
            break;
        }
        if !out.iter().any(|x| x.starts_with(&h)) {
            out.push(h);
        }
    }
    out
}

fn results(app: &App) -> (Vec<SearchResult>, String) {
    let v = &app.vault;
    let query = app.home_query.trim();
    if query.is_empty() {
        return (Vec::new(), String::new());
    }
    let person_pos = |id: u64| v.people.iter().position(|p| p.id == id).unwrap_or(usize::MAX);
    let mut found: Vec<&Account> = v
        .accounts
        .iter()
        .filter(|a| {
            let person = v.person(a.person_id).map(|p| p.name.as_str()).unwrap_or("");
            let cat = v.category(a.category_id).map(|c| c.name.as_str()).unwrap_or("");
            let hay = format!("{} {} {} {} {} {} {} {}", a.kind_words(), a.service, a.url, a.login, a.bind, a.note, person, cat);
            search::matches(&hay, query)
        })
        .collect();
    found.sort_by_key(|a| (person_pos(a.person_id), a.service.to_lowercase()));
    let total = found.len();
    let now = totp::unix_now();
    let items = found
        .into_iter()
        .take(MAX_RESULTS)
        .map(|a| {
            let (chip, chip_fg, chip_bg) = chip_for(v, a);
            let color = crate::view::account_color(v, a);
            let code = if a.totp_secret.is_empty() {
                String::new()
            } else {
                totp::code_at(&a.totp_secret, now).map(|c| format!("{} {}", &c[..3], &c[3..])).unwrap_or_default()
            };
            SearchResult {
                id: a.id as i32,
                person_id: a.person_id as i32,
                name: a.service.clone().into(),
                owner: v.person(a.person_id).map(|p| p.name.clone()).unwrap_or_default().into(),
                login: a.login.clone().into(),
                initial: util::initial(&a.service).into(),
                chip: chip.into(),
                chip_fg,
                chip_bg,
                logo_fg: fg(color),
                logo_bg: bg(color),
                has_totp: !code.is_empty(),
                copy_label: match a.keys.len() {
                    0 => "Копировать пароль",
                    1 => "Копировать ключ",
                    _ => "Копировать ключи",
                }
                .into(),
                code: code.into(),
            }
        })
        .collect();
    let line = match total {
        0 => "Ничего не нашлось. Скоро такие вопросы можно будет задать ассистенту.".to_string(),
        n if n > MAX_RESULTS => format!("Нашлось: {n}, показаны первые {MAX_RESULTS}"),
        n => format!("Нашлось: {n}"),
    };
    (items, line)
}

/// Первый найденный аккаунт: по Enter в строке поиска открываем его.
pub fn first_result(app: &App) -> Option<(u64, u64)> {
    let (items, _) = results(app);
    items.first().map(|r| (r.person_id as u64, r.id as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn demo_attention_has_expected_items() {
        let v = demo::vault();
        let items = attention(&v);
        let titles: Vec<String> = items.iter().map(|i| i.title.to_string()).collect();
        assert!(titles.iter().any(|t| t.contains("Ozon и VK на старом пароле «Доверенные»")), "{titles:?}");
        assert!(titles.iter().any(|t| t.contains("У Steam осталось 2 резервных кода")), "{titles:?}");
        assert!(titles.iter().any(|t| t.contains("(Семейный)")), "{titles:?}");
    }

    #[test]
    fn key_records_do_not_ask_for_password() {
        let mut v = demo::vault();
        let family = v.find_person_by_name("Семейный").unwrap();
        let trusted = v.find_category_by_name("Доверенные").unwrap();
        let before = attention(&v).len();
        let id = v.alloc_id();
        v.accounts.push(Account { id, person_id: family, category_id: trusted, service: "Антивирус".into(), keys: vec!["AAAA-1111".into()], created: "2015-01-01T10:00:00+03:00".into(), ..Default::default() });
        assert_eq!(attention(&v).len(), before);
    }

    #[test]
    fn people_tiles_end_with_add_tile() {
        let v = demo::vault();
        let rows = people_rows(&v);
        use slint::Model;
        let first = rows.row_data(0).unwrap();
        let tiles: Vec<PersonTile> = first.items.iter().collect();
        assert_eq!(tiles.len(), TILES_PER_ROW);
        assert!(tiles[3].add);
        assert!(tiles[0].me);
    }
}
