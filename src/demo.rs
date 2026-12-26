//! Выдуманные данные для разработки и показа. Настоящих паролей здесь нет.

use crate::model::{Account, BackupCode, Category, CategoryKind, Person, Vault, FORMAT_VERSION};
use crate::util;

pub fn vault() -> Vault {
    let now = util::now();
    let mut v = Vault {
        format: FORMAT_VERSION,
        modified: now.clone(),
        changes: 0,
        next_id: 1,
        people: vec![],
        categories: vec![],
        shared: vec![],
        accounts: vec![],
    };
    let personal = v.alloc_id();
    let work = v.alloc_id();
    let family = v.alloc_id();
    v.people = vec![
        Person { id: personal, name: "Личный".into(), color: 0 },
        Person { id: work, name: "Рабочий".into(), color: 2 },
        Person { id: family, name: "Семейный".into(), color: 4 },
    ];
    let trusted = v.alloc_id();
    let untrusted = v.alloc_id();
    let unique = v.alloc_id();
    v.categories = vec![
        Category { id: trusted, name: "Доверенные".into(), color: 0, kind: CategoryKind::Shared },
        Category { id: untrusted, name: "Недоверенные".into(), color: 5, kind: CategoryKind::Shared },
        Category { id: unique, name: "Уникальные".into(), color: 1, kind: CategoryKind::Individual },
    ];
    v.insert_shared_version(personal, trusted, 3, "Copper-Fox-18", "2024-05-02T10:00:00+03:00");
    v.insert_shared_version(personal, trusted, 4, "Granite-Owl-73", "2026-03-12T10:00:00+03:00");
    v.insert_shared_version(personal, untrusted, 2, "Paper-Kite-05", "2023-06-14T10:00:00+03:00");
    v.insert_shared_version(work, trusted, 1, "Amber-Delta-40", "2025-02-10T10:00:00+03:00");
    v.insert_shared_version(work, trusted, 2, "Quartz-Pilot-92", "2026-09-01T10:00:00+03:00");
    v.insert_shared_version(family, untrusted, 1, "Sunny-Garden-11", "2021-02-03T10:00:00+03:00");

    let codes = |list: &[&str], used: usize| -> Vec<BackupCode> {
        list.iter().enumerate().map(|(i, c)| BackupCode { code: c.to_string(), used: i < used }).collect()
    };

    struct Row<'a> {
        profile: u64,
        cat: u64,
        service: &'a str,
        url: &'a str,
        login: &'a str,
        pw: &'a str,
        ver: Option<u32>,
        bind: &'a str,
        note: &'a str,
        updated: &'a str,
    }
    let rows = [
        Row { profile: personal, cat: trusted, service: "Госуслуги", url: "gosuslugi.ru", login: "ivan@example.ru", pw: "", ver: Some(4), bind: "Код по СМС на +7 900 000-12-12", note: "Вход с подтверждением по СМС", updated: "2026-03-12T10:00:00+03:00" },
        Row { profile: personal, cat: trusted, service: "Ozon", url: "ozon.ru", login: "ivan@example.ru", pw: "", ver: Some(3), bind: "Почта ivan@example.ru", note: "Привязана карта, вход по коду из СМС", updated: "2024-05-02T10:00:00+03:00" },
        Row { profile: personal, cat: trusted, service: "VK", url: "vk.com", login: "+7 900 000-12-12", pw: "", ver: Some(3), bind: "Телефон +7 900 000-12-12", note: "Вход с кодом из приложения-аутентификатора", updated: "2024-05-02T10:00:00+03:00" },
        Row { profile: personal, cat: trusted, service: "Яндекс ID", url: "id.yandex.ru", login: "ivan@example.ru", pw: "", ver: Some(4), bind: "Телефон +7 900 000-12-12", note: "Через него входит Кинопоиск", updated: "2026-03-12T10:00:00+03:00" },
        Row { profile: personal, cat: unique, service: "Сбербанк Онлайн", url: "online.sberbank.ru", login: "ivan_p", pw: "Lilac-Teapot-42", ver: None, bind: "Код по СМС на +7 900 000-12-12", note: "Кодовое слово для звонка в банк: черёмуха", updated: "2025-11-20T10:00:00+03:00" },
        Row { profile: personal, cat: unique, service: "Steam", url: "store.steampowered.com", login: "ivan_games", pw: "Velvet-Comet-61", ver: None, bind: "Почта ivan@example.ru", note: "Если телефон потерян, входить по резервным кодам", updated: "2025-01-08T10:00:00+03:00" },
        Row { profile: personal, cat: untrusted, service: "Авито", url: "avito.ru", login: "ivan@example.ru", pw: "", ver: Some(2), bind: "Телефон +7 900 000-12-12", note: "", updated: "2023-06-14T10:00:00+03:00" },
        Row { profile: personal, cat: untrusted, service: "Хабр", url: "habr.com", login: "ivan_dev", pw: "", ver: Some(2), bind: "Почта ivan@example.ru", note: "", updated: "2023-06-14T10:00:00+03:00" },
        Row { profile: personal, cat: untrusted, service: "Кинопоиск", url: "kinopoisk.ru", login: "ivan@example.ru", pw: "", ver: Some(2), bind: "Вход через Яндекс ID", note: "Подписка до августа", updated: "2023-06-14T10:00:00+03:00" },
        Row { profile: work, cat: unique, service: "Корпоративная почта", url: "mail.company.example", login: "ivan.petrov@company.example", pw: "Cedar-Lamp-58", ver: None, bind: "Рабочий телефон", note: "Пароль меняется раз в 90 дней", updated: "2026-10-03T10:00:00+03:00" },
        Row { profile: work, cat: trusted, service: "Jira", url: "jira.company.example", login: "ivan.petrov", pw: "", ver: Some(2), bind: "Единый вход компании", note: "", updated: "2026-09-01T10:00:00+03:00" },
        Row { profile: work, cat: trusted, service: "Confluence", url: "wiki.company.example", login: "ivan.petrov", pw: "", ver: Some(1), bind: "Единый вход компании", note: "Пароль сменить при следующем входе", updated: "2025-02-10T10:00:00+03:00" },
        Row { profile: work, cat: unique, service: "GitLab", url: "gitlab.company.example", login: "ipetrov", pw: "Harbor-Maple-27", ver: None, bind: "Код из приложения-аутентификатора", note: "", updated: "2026-06-18T10:00:00+03:00" },
        Row { profile: work, cat: unique, service: "VPN", url: "vpn.company.example", login: "ipetrov", pw: "North-Cobalt-63", ver: None, bind: "Сертификат на рабочем ноутбуке", note: "Клиент OpenVPN, профиль «Офис»", updated: "2026-04-07T10:00:00+03:00" },
        Row { profile: family, cat: unique, service: "Домашний роутер", url: "192.168.0.1", login: "admin", pw: "Willow-Ridge-14", ver: None, bind: "", note: "Сеть Wi-Fi «Home-5G», пароль сети на наклейке снизу", updated: "2019-08-21T10:00:00+03:00" },
        Row { profile: family, cat: untrusted, service: "ЖКХ, личный кабинет", url: "lk.zhkh.example", login: "Лицевой счёт 1234567", pw: "", ver: Some(1), bind: "Почта family@example.ru", note: "Показания счётчиков до 25 числа", updated: "2021-02-03T10:00:00+03:00" },
        Row { profile: family, cat: untrusted, service: "Онлайн-кинотеатр", url: "cinema.example", login: "family@example.ru", pw: "", ver: Some(1), bind: "Почта family@example.ru", note: "Семейная подписка на 4 экрана", updated: "2021-02-03T10:00:00+03:00" },
    ];
    for r in rows {
        let id = v.alloc_id();
        let (phone, email, bind) = crate::model::split_bind(r.bind);
        let mut a = Account {
            id,
            person_id: r.profile,
            category_id: r.cat,
            service: r.service.into(),
            url: r.url.into(),
            login: r.login.into(),
            password: r.pw.into(),
            shared_version: r.ver,
            phone,
            email,
            bind,
            note: r.note.into(),
            created: "2023-01-04T10:00:00+03:00".into(),
            updated: r.updated.into(),
            password_changed: r.updated.into(),
            ..Default::default()
        };
        if r.service == "VK" {
            // Общеизвестный тестовый ключ из документации, не настоящий.
            a.totp_secret = "JBSWY3DPEHPK3PXP".into();
            a.backup_codes = codes(&["4417 9023", "6150 3381", "8842 1170", "2093 5576", "7731 0469", "5208 6613", "9316 2284", "1457 8890"], 2);
        }
        if r.service == "GitLab" {
            a.totp_secret = "KRSXG5CTMVRXEZLU".into();
        }
        if r.service == "Steam" {
            a.backup_codes = codes(&["R7K2 9QMX", "T4WP 2LCZ", "H8NV 6ARD", "B3JF 7YSE", "M5QG 1KTU"], 3);
        }
        v.accounts.push(a);
    }
    let id = v.alloc_id();
    v.accounts.push(Account {
        id,
        person_id: work,
        category_id: unique,
        service: "Офисный пакет".into(),
        login: "Лицензия на 2 компьютера".into(),
        keys: vec!["DEMO1-AAAAA-22222-BBBBB-33333".into(), "DEMO2-CCCCC-44444-DDDDD-55555".into()],
        note: "Куплена в марте 2026".into(),
        created: "2026-03-20T10:00:00+03:00".into(),
        updated: "2026-03-20T10:00:00+03:00".into(),
        ..Default::default()
    });
    v
}
