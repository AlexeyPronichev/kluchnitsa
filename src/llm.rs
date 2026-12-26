//! Запуск llama-server из папки приложения и разговор с ним по HTTP на 127.0.0.1.
//! Сервер слушает только локальный адрес, в сеть ничего не уходит.
//! Процесс сервера привязан к Ключнице: закрылась она — закрывается и он.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

/// Где лежат движок и модель: папки `llama` и `model` рядом с папкой `data`.
pub struct AiFiles {
    pub server: PathBuf,
    pub model: PathBuf,
}

/// Что делать, если движка или модели нет.
const FETCH_HINT: &str = "Запусти «скачать-модель.cmd» в папке программы: он скачает движок и модель (около 7 ГБ).";

pub fn find_files(app_dir: &Path) -> Result<AiFiles> {
    let server = app_dir.join("llama").join("llama-server.exe");
    if !server.exists() {
        bail!("не нашёл {}. {FETCH_HINT}", server.display());
    }
    let model_dir = app_dir.join("model");
    let mut models: Vec<PathBuf> = std::fs::read_dir(&model_dir)
        .map(|dir| dir.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    models.retain(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        name.ends_with(".gguf") && !name.starts_with("mmproj")
    });
    let model = choose_model(models)
        .with_context(|| format!("в {} нет файла модели .gguf. {FETCH_HINT}", model_dir.display()))?;
    Ok(AiFiles { server, model })
}

/// Модель, на которой проверен ассистент. Если в папке осталась и прежняя, берём эту.
const MODEL: &str = "gemma-4-12b";

/// Какой файл открыть: первую часть полного набора или модель одним файлом. Недокачанный набор — в последнюю очередь.
fn choose_model(mut models: Vec<PathBuf>) -> Option<PathBuf> {
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    models.sort();
    let names: Vec<String> = models.iter().map(name).collect();
    let complete = |n: &str| match n.split_once("-00001-of-") {
        Some((base, tail)) => {
            let count: usize = tail.trim_end_matches(".gguf").parse().unwrap_or(0);
            (1..=count).all(|i| names.contains(&format!("{base}-{i:05}-of-{tail}")))
        }
        None => !n.contains("-of-"),
    };
    models.iter().min_by_key(|p| (!complete(&name(p)), !name(p).starts_with(MODEL))).cloned()
}

pub struct Server {
    child: Child,
    pub port: u16,
    _job: Job,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0").context("не удалось занять локальный порт")?;
    Ok(l.local_addr()?.port())
}

pub fn start(files: &AiFiles) -> Result<Server> {
    let port = free_port()?;
    let mut cmd = Command::new(&files.server);
    cmd.arg("-m")
        .arg(&files.model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--jinja", "-ngl", "999", "-c", "16384", "-np", "1"])
        .current_dir(files.server.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().with_context(|| format!("не удалось запустить {}", files.server.display()))?;
    let job = Job::bind(&child);
    Ok(Server { child, port, _job: job })
}

impl Server {
    /// Сервер ещё жив?
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

/// Ждёт, пока модель загрузится. 503 — ещё грузится, 200 — готова.
pub fn wait_ready(port: u16, limit: Duration) -> Result<()> {
    let start = Instant::now();
    loop {
        if let Ok((200, _)) = request(port, "GET", "/health", None, Duration::from_secs(5)) {
            return Ok(());
        }
        if start.elapsed() > limit {
            bail!("модель не загрузилась за {} с", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Модель зациклилась: последние абзацы повторяются подряд. Возвращает место, где начинаются повторы.
fn loop_start(text: &str) -> Option<usize> {
    const TIMES: usize = 4;
    let mut parts: Vec<(usize, &str)> = Vec::new();
    let mut at = 0;
    for part in text.split_inclusive("\n\n") {
        if part.ends_with("\n\n") && !part.trim().is_empty() {
            parts.push((at, part.trim()));
        }
        at += part.len();
    }
    for period in 1..=3 {
        let Some(first) = parts.len().checked_sub(period * TIMES) else { break };
        let tail = &parts[first..];
        let size: usize = tail[..period].iter().map(|p| p.1.chars().count()).sum();
        if size >= 40 && (period..tail.len()).all(|i| tail[i].1 == tail[i - period].1) {
            return Some(tail[period].0);
        }
    }
    None
}

/// Запрос к модели; ответ приходит по частям: `on_text` получает весь текст, написанный к этому моменту,
/// и может остановить модель, вернув `false`.
/// Вызовы инструментов собираются из кусочков. Возвращает ответ в том же виде, что и `chat`.
pub fn chat_stream(port: u16, body: &Value, mut on_text: impl FnMut(&str) -> bool) -> Result<Value> {
    use std::io::{BufRead, BufReader};

    let mut body = body.clone();
    body["stream"] = Value::Bool(true);
    let bytes = serde_json::to_vec(&body)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    s.set_read_timeout(Some(Duration::from_secs(300)))?;
    s.set_write_timeout(Some(Duration::from_secs(30)))?;
    let head = format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: text/event-stream\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(&bytes)?;

    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let status: u16 = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut chunked = false;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let l = line.to_ascii_lowercase();
        if l.starts_with("transfer-encoding:") && l.contains("chunked") {
            chunked = true;
        }
    }
    if status != 200 {
        let mut rest = Vec::new();
        r.read_to_end(&mut rest)?;
        let rest = if chunked { dechunk(&rest).unwrap_or(rest) } else { rest };
        bail!("модель ответила ошибкой {status}: {}", String::from_utf8_lossy(&rest).chars().take(300).collect::<String>());
    }

    let mut pending: Vec<u8> = Vec::new();
    let mut content = String::new();
    let mut calls: Vec<(String, String, String)> = Vec::new();
    let mut done = false;
    while !done {
        let piece = if chunked {
            line.clear();
            if r.read_line(&mut line)? == 0 {
                break;
            }
            let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
            if size == 0 {
                break;
            }
            let mut buf = vec![0u8; size];
            r.read_exact(&mut buf)?;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf)?;
            buf
        } else {
            let mut buf = vec![0u8; 8192];
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            buf.truncate(n);
            buf
        };
        pending.extend_from_slice(&piece);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let raw: Vec<u8> = pending.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&raw);
            let Some(data) = text.trim().strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                done = true;
                break;
            }
            let event: Value = serde_json::from_str(data).context("не удалось разобрать ответ модели")?;
            if let Some(err) = event.get("error") {
                bail!("модель ответила ошибкой: {err}");
            }
            let delta = &event["choices"][0]["delta"];
            if let Some(t) = delta["content"].as_str() {
                if !t.is_empty() {
                    content.push_str(t);
                    if let Some(end) = content.ends_with('\n').then(|| loop_start(&content)).flatten() {
                        content.truncate(end);
                        done = true;
                        break;
                    }
                    // соединение закроется, и сервер перестанет писать ответ
                    if !on_text(&content) {
                        bail!("ответ остановлен");
                    }
                }
            }
            if let Some(list) = delta["tool_calls"].as_array() {
                for tc in list {
                    let i = tc["index"].as_u64().unwrap_or(0) as usize;
                    while calls.len() <= i {
                        calls.push(Default::default());
                    }
                    if let Some(id) = tc["id"].as_str() {
                        calls[i].0 = id.to_string();
                    }
                    if let Some(n) = tc["function"]["name"].as_str() {
                        calls[i].1.push_str(n);
                    }
                    if let Some(a) = tc["function"]["arguments"].as_str() {
                        calls[i].2.push_str(a);
                    }
                }
            }
        }
    }

    let mut message = serde_json::json!({"role": "assistant", "content": content});
    if !calls.is_empty() {
        let list: Vec<Value> = calls
            .into_iter()
            .enumerate()
            .map(|(i, (id, name, args))| {
                let id = if id.is_empty() { format!("call_{i}") } else { id };
                serde_json::json!({"id": id, "type": "function", "function": {"name": name, "arguments": args}})
            })
            .collect();
        message["tool_calls"] = Value::Array(list);
    }
    Ok(serde_json::json!({"choices": [{"message": message}]}))
}

/// Простейший HTTP/1.1 к локальному серверу: одно соединение на запрос.
fn request(port: u16, method: &str, path: &str, body: Option<&[u8]>, timeout: Duration) -> Result<(u16, Vec<u8>)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(Duration::from_secs(30)))?;
    let body = body.unwrap_or(&[]);
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    parse_response(&raw)
}

fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| anyhow!("пустой ответ сервера"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let rest = &raw[split + 4..];
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| anyhow!("непонятный ответ сервера"))?;
    let chunked = lines.any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let body = if chunked { dechunk(rest)? } else { rest.to_vec() };
    Ok((status, body))
}

fn dechunk(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n").ok_or_else(|| anyhow!("битый ответ сервера"))?;
        let size_text = String::from_utf8_lossy(&data[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("0").trim(), 16)?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            bail!("ответ сервера оборвался");
        }
        out.extend_from_slice(&data[..size]);
        data = &data[(size + 2).min(data.len())..];
    }
    Ok(out)
}

/// Объект задания Windows: когда Ключница закрывается (даже аварийно), сервер завершается тоже.
struct Job(#[allow(dead_code)] isize);

impl Job {
    #[cfg(windows)]
    fn bind(child: &Child) -> Job {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Job(0);
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            AssignProcessToJobObject(job, child.as_raw_handle() as _);
            // Дескриптор задания живёт до конца процесса Ключницы: закрывать его не нужно.
            Job(job as isize)
        }
    }

    #[cfg(not(windows))]
    fn bind(_child: &Child) -> Job {
        Job(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_model_is_preferred_when_complete() {
        let pick = |names: &[&str]| choose_model(names.iter().map(PathBuf::from).collect()).map(|p| p.display().to_string());
        let gemma: Vec<String> = (1..=4).map(|i| format!("gemma-4-12b-it-qat-q4_0-{i:05}-of-00004.gguf")).collect();
        let mut all: Vec<&str> = gemma.iter().map(String::as_str).collect();
        all.push("Qwen3.5-9B-Q6_K.gguf");
        assert_eq!(pick(&all).as_deref(), Some(gemma[0].as_str()));
        // одна часть ещё не скачана: работает прежняя модель
        all.remove(2);
        assert_eq!(pick(&all).as_deref(), Some("Qwen3.5-9B-Q6_K.gguf"));
        assert_eq!(pick(&["Qwen3.5-9B-Q6_K.gguf", "gemma-4-12b-it-qat-q4_0.gguf"]).as_deref(), Some("gemma-4-12b-it-qat-q4_0.gguf"));
        assert_eq!(pick(&["другая.gguf"]).as_deref(), Some("другая.gguf"));
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn endless_repeats_are_cut() {
        let start = "Готово, вот ответ.\n\n";
        let part = "---\n\nПонял, что нужно было просто подтвердить, сделано!\n\n";
        let looped = format!("{start}{}", part.repeat(4));
        let end = loop_start(&looped).expect("повторы найдены");
        assert_eq!(&looped[..end], format!("{start}{part}"));
        assert_eq!(loop_start(&format!("{start}{}", part.repeat(3))), None);
        assert_eq!(loop_start("да\n\nда\n\nда\n\nда\n\nда\n\n"), None, "короткие повторы не считаются");
    }

    #[test]
    fn parses_plain_and_chunked() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        assert_eq!(parse_response(plain).unwrap(), (200, b"ok".to_vec()));
        let chunked = b"HTTP/1.1 503 Service Unavailable\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nLoad\r\n3\r\ning\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), (503, b"Loading".to_vec()));
    }
}
