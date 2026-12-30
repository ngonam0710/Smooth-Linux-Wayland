//! HTTPS requests via `curl` (zero extra TLS crate bloat, respects system CA certificates & proxies).
use crate::{Error, Result};
use std::process::Command;

pub fn get(url: &str) -> Result<String> {
    let bytes = fetch(url, 8 * 1024 * 1024, |_| {})?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

pub fn missing(e: &Error) -> bool {
    e.contains("404")
}

pub fn fetch(url: &str, limit: usize, mut so_far: impl FnMut(usize)) -> Result<Vec<u8>> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "--max-filesize",
            &limit.to_string(),
            "-A",
            "Smooth-Linux/0.6",
            "-w",
            "\n__HTTP_CODE:%{http_code}",
            url,
        ])
        .output()
        .map_err(|e| format!("curl failed: {e}"))?;

    let raw = out.stdout;
    let marker = b"\n__HTTP_CODE:";
    if let Some(pos) = raw.windows(marker.len()).rposition(|w| w == marker) {
        let code = String::from_utf8_lossy(&raw[pos + marker.len()..]).trim().to_string();
        let body = raw[..pos].to_vec();
        if !out.status.success() || code.starts_with('4') || code.starts_with('5') {
            return Err(format!("HTTP {code} for {url}"));
        }
        so_far(body.len());
        return Ok(body);
    }

    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    so_far(raw.len());
    Ok(raw)
}
