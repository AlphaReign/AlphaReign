//! `ar-bench shots DIR BASE USER PASSWORD PATH...`: opens the web app in headless Chrome, signs in
//! as USER, and saves a screenshot of each PATH (a page of the app, such as `/` or `/titles/2`) in
//! DIR as shot-N.png. For looking at pages the way a person sees them, without a window on screen.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::CHROME;

const PORT: u16 = 9333;

struct Tab {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next: u64,
}

impl Tab {
    /// Send one DevTools command and wait for its answer (events in between are skipped).
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.socket.send(Message::Text(json!({"id": id, "method": method, "params": params}).to_string())).await?;
        while let Some(message) = self.socket.next().await {
            let Message::Text(text) = message? else { continue };
            let value: Value = serde_json::from_str(&text)?;
            if value["id"].as_u64() == Some(id) {
                if let Some(error) = value.get("error") {
                    bail!("{method}: {error}");
                }
                return Ok(value["result"].clone());
            }
        }
        bail!("Chrome closed the connection")
    }

    async fn eval(&mut self, expression: &str) -> Result<Value> {
        let result = self
            .call("Runtime.evaluate", json!({"expression": expression, "awaitPromise": true, "returnByValue": true}))
            .await?;
        Ok(result["result"]["value"].clone())
    }

    async fn open(&mut self, url: &str) -> Result<()> {
        self.call("Page.navigate", json!({"url": url})).await?;
        // The app loads its data after the page: wait until nothing has changed for a while.
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let busy = self.eval("document.readyState !== 'complete' || !!document.querySelector('[data-slot=skeleton], .animate-spin')").await?;
            if busy == json!(false) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        Ok(())
    }
}

pub async fn shots(dir: &Path, base: &str, user: &str, password: &str, paths: &[String]) -> Result<()> {
    let profile = dir.join("chrome-shots");
    let mut chrome = std::process::Command::new(CHROME)
        .args([
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--use-mock-keychain",
            "--password-store=basic",
        ])
        .args(["--window-size=1440,1000", "--hide-scrollbars", &format!("--remote-debugging-port={PORT}")])
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("about:blank")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("start Chrome")?;
    let result = async {
        let client = reqwest::Client::new();
        let mut list = Value::Null;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if let Ok(r) = client.get(format!("http://127.0.0.1:{PORT}/json/list")).send().await {
                list = r.json().await?;
                break;
            }
        }
        let ws = list
            .as_array()
            .and_then(|tabs| tabs.iter().find(|t| t["type"] == "page"))
            .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            .context("no page in Chrome")?
            .to_string();
        let (socket, _) = tokio_tungstenite::connect_async(ws).await?;
        let mut tab = Tab { socket, next: 0 };
        tab.call("Page.enable", json!({})).await?;
        tab.open(&format!("{base}/")).await?;
        let login = format!(
            "fetch('/api/v1/auth/login', {{method: 'POST', headers: {{'Content-Type': 'application/json'}}, body: JSON.stringify({{username: {}, password: {}}})}}).then(r => r.status)",
            json!(user),
            json!(password)
        );
        let status = tab.eval(&login).await?;
        if status != json!(200) {
            bail!("sign-in answered {status}");
        }
        let mut n = 0;
        for wanted in paths {
            // "@WxH": the screen from here on (below 800 wide: a phone, with touch).
            if let Some(size) = wanted.strip_prefix('@') {
                let (w, h) = size.split_once('x').context("@WIDTHxHEIGHT")?;
                let (w, h): (u32, u32) = (w.parse()?, h.parse()?);
                let phone = w < 800;
                tab.call(
                    "Emulation.setDeviceMetricsOverride",
                    json!({"width": w, "height": h, "deviceScaleFactor": if phone { 2 } else { 1 }, "mobile": phone}),
                )
                .await?;
                tab.call("Emulation.setTouchEmulationEnabled", json!({"enabled": phone})).await?;
                continue;
            }
            // "PATH|TEXT|N": open PATH, then press the Nth button that says TEXT ("aria:LABEL" for a
            // button by the start of its label), as a mouse or a finger would.
            let mut parts = wanted.split('|');
            let path = parts.next().unwrap_or("/");
            tab.open(&format!("{base}{path}")).await?;
            if let Some(text) = parts.next() {
                let nth: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                let test = match text.strip_prefix("aria:") {
                    Some(label) => format!("(b.getAttribute('aria-label') || '').startsWith({})", json!(label)),
                    None => format!("b.textContent.trim() === {}", json!(text)),
                };
                let find = format!(
                    "(() => {{ const b = [...document.querySelectorAll('button')].filter(b => {test})[{}]; if (!b) return null; b.scrollIntoView({{block: 'center'}}); const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] }})()",
                    nth.saturating_sub(1)
                );
                let at = tab.eval(&find).await?;
                let (Some(x), Some(y)) = (at[0].as_f64(), at[1].as_f64()) else { bail!("no button {text} on {path}") };
                for kind in ["mousePressed", "mouseReleased"] {
                    tab.call("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1})).await?;
                }
                tokio::time::sleep(Duration::from_millis(1200)).await;
            }
            let shot = tab.call("Page.captureScreenshot", json!({"format": "png", "captureBeyondViewport": true})).await?;
            let data = shot["data"].as_str().context("no picture")?;
            let file = dir.join(format!("shot-{n}.png"));
            std::fs::write(&file, decode_base64(data)?)?;
            println!("{path} -> {}", file.display());
            n += 1;
        }
        Ok(())
    }
    .await;
    let _ = chrome.kill();
    let _ = chrome.wait();
    let _ = std::fs::remove_dir_all(&profile);
    result
}

fn decode_base64(text: &str) -> Result<Vec<u8>> {
    let value = |c: u8| -> Result<u32> {
        Ok(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => bail!("not base64"),
        } as u32)
    };
    let bytes: Vec<u8> = text.bytes().filter(|b| *b != b'=' && !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}
