//! Check GitHub for a newer release and download its installer.
//!
//! Uses curl.exe (built into Windows 10 and 11), falling back to PowerShell,
//! so no extra libraries are needed.

use std::path::PathBuf;
use std::process::Command;

pub const REPO: &str = "planetpannett/flash-size";

#[derive(Clone, Debug)]
pub struct Release {
    /// "0.4.0"
    pub version: String,
    pub notes: String,
    pub page: String,
    /// (download address, file name) of the Setup .exe
    pub installer: Option<(String, String)>,
    /// SHA-256 GitHub lists for it (lower-case hex; empty if there isn't one)
    pub sha256: String,
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// "v1.2.10" -> [1, 2, 10]
fn parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '+'])
        .map_while(|p| p.parse().ok())
        .collect()
}

/// Is `remote` a later version than `local`?
pub fn newer(remote: &str, local: &str) -> bool {
    let (a, b) = (parts(remote), parts(local));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Every string value of `"key"` in a JSON text, in order.
fn string_values(json: &str, key: &str) -> Vec<String> {
    let pat = format!("\"{key}\"");
    let b = json.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = json[from..].find(&pat) {
        let mut i = from + pos + pat.len();
        from = i;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b':' {
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'"' {
            continue;
        }
        if let Some((s, end)) = parse_string(json, i + 1) {
            out.push(s);
            from = end;
        }
    }
    out
}

/// Read a JSON string starting just after its opening quote.
/// Returns the text and the index after the closing quote.
fn parse_string(json: &str, start: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = json[start..].char_indices();
    let mut pending_high: Option<u16> = None;
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, start + i + 1)),
            '\\' => {
                let (_, e) = chars.next()?;
                match e {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' | 'f' => {}
                    'u' => {
                        let mut v: u16 = 0;
                        for _ in 0..4 {
                            let (_, h) = chars.next()?;
                            v = v * 16 + h.to_digit(16)? as u16;
                        }
                        if (0xD800..0xDC00).contains(&v) {
                            pending_high = Some(v);
                            continue;
                        }
                        if let Some(hi) = pending_high.take() {
                            if let Some(ch) = char::decode_utf16([hi, v]).next().and_then(|r| r.ok()) {
                                out.push(ch);
                            }
                        } else if let Some(ch) = char::from_u32(v as u32) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other),
                }
            }
            c => out.push(c),
        }
        pending_high = None;
    }
    None
}

/// Read GitHub's "latest release" answer.
pub fn parse(json: &str) -> Result<Release, String> {
    let tag = string_values(json, "tag_name")
        .into_iter()
        .next()
        .ok_or_else(|| {
            string_values(json, "message")
                .into_iter()
                .next()
                .unwrap_or_else(|| "GitHub sent an unexpected answer".into())
        })?;
    let page = string_values(json, "html_url")
        .into_iter()
        .next()
        .unwrap_or_else(|| format!("https://github.com/{REPO}/releases"));
    let notes = string_values(json, "body").into_iter().next().unwrap_or_default();
    let installer = string_values(json, "browser_download_url").into_iter().find_map(|u| {
        let name = u.rsplit('/').next().unwrap_or("").to_string();
        let l = name.to_lowercase();
        (l.ends_with(".exe") && l.contains("setup")).then_some((u, name))
    });
    let sha256 = installer.as_ref().map(|(url, _)| checksum(json, url)).unwrap_or_default();
    Ok(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        notes,
        page,
        installer,
        sha256,
    })
}

/// The SHA-256 listed for the file at `url`: in GitHub's answer each file's "digest" comes just
/// before its "browser_download_url".
fn checksum(json: &str, url: &str) -> String {
    let before = json.find(url).map(|i| &json[..i]).unwrap_or("");
    let own = before.rfind("\"digest\"").map(|i| &before[i..]).unwrap_or("");
    // (not the one of the file before it)
    if own.matches("browser_download_url").count() != 1 {
        return String::new();
    }
    string_values(own, "digest")
        .first()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let o = cmd.output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        Err(if err.is_empty() { format!("{program} failed") } else { err })
    }
}

fn fetch(url: &str) -> Result<String, String> {
    let curl = run(
        "curl.exe",
        &[
            "-sSL",
            "--max-time",
            "20",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: FlashSize",
            url,
        ],
    );
    match curl {
        Ok(t) => Ok(t),
        Err(first) => {
            let script = format!(
                "[Net.ServicePointManager]::SecurityProtocol='Tls12'; (Invoke-WebRequest -UseBasicParsing -Uri '{url}' -Headers @{{'User-Agent'='FlashSize';'Accept'='application/vnd.github+json'}}).Content"
            );
            run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &script])
                .map_err(|e| format!("Couldn't reach GitHub ({first}; {e})"))
        }
    }
}

/// Ask GitHub for the latest release.
pub fn latest() -> Result<Release, String> {
    let json = fetch(&format!("https://api.github.com/repos/{REPO}/releases/latest"))?;
    parse(&json)
}

/// Download the installer into the temp folder.
pub fn download(url: &str, name: &str, sha256: &str) -> Result<PathBuf, String> {
    if sha256.is_empty() {
        return Err("GitHub hasn't listed a checksum for this download yet. Try again later".into());
    }
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || ".-_".contains(c) { c } else { '_' })
        .collect();
    let dest = std::env::temp_dir().join(safe);
    let d = dest.display().to_string();
    let curl = run("curl.exe", &["-sSLf", "--max-time", "600", "-A", "FlashSize", "-o", &d, url]);
    if curl.is_err() {
        let script = format!(
            "[Net.ServicePointManager]::SecurityProtocol='Tls12'; Invoke-WebRequest -UseBasicParsing -Uri '{url}' -OutFile '{}'",
            d.replace('\'', "''")
        );
        run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &script])?;
    }
    match std::fs::metadata(&dest) {
        Ok(m) if m.len() > 100_000 => {}
        _ => return Err("The download didn't finish".into()),
    }
    // Exactly the file that was released, not a damaged or swapped one
    if file_sha256(&dest).map_err(|e| format!("Couldn't check the download ({e})"))? != sha256 {
        let _ = std::fs::remove_file(&dest);
        return Err("The download doesn't match the released file, so it was thrown away. Try again".into());
    }
    Ok(dest)
}

fn file_sha256(p: &std::path::Path) -> std::io::Result<String> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        let (a, b) = ("ab".repeat(32), "cd".repeat(32));
        let file = |name: &str, digest: &str| format!("{{\"name\":\"{name}\",\"digest\":{digest},\"browser_download_url\":\"https://x/{name}\"}}");
        let json = format!("{{\"tag_name\":\"v9.0.0\",\"assets\":[{},{}]}}", file("notes.txt", &format!("\"sha256:{a}\"")), file("App-Setup.exe", &format!("\"sha256:{b}\"")));
        assert_eq!(parse(&json).unwrap().sha256, b);
        // none listed for the setup: never the other file's
        let json = format!("{{\"tag_name\":\"v9.0.0\",\"assets\":[{},{{\"browser_download_url\":\"https://x/App-Setup.exe\"}}]}}", file("notes.txt", &format!("\"sha256:{a}\"")));
        assert_eq!(parse(&json).unwrap().sha256, "");
        let json = format!("{{\"tag_name\":\"v9.0.0\",\"assets\":[{}]}}", file("App-Setup.exe", "null"));
        assert_eq!(parse(&json).unwrap().sha256, "");
        let f = std::env::temp_dir().join(format!("sum-{}", std::process::id()));
        std::fs::write(&f, "abc").unwrap();
        assert_eq!(file_sha256(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_file(f);
    }

    #[test]
    fn versions() {
        assert!(newer("v0.4.0", "0.3.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.99.1"));
        assert!(!newer("v0.3.0", "0.3.0"));
        assert!(!newer("0.2.9", "0.3.0"));
        assert!(!newer("v0.3", "0.3.0"));
    }

    #[test]
    fn reads_release() {
        let json = r###"{
  "url": "https://api.github.com/repos/x/y/releases/1",
  "html_url": "https://github.com/x/y/releases/tag/v0.4.0",
  "author": { "login": "x", "html_url": "https://github.com/x" },
  "tag_name": "v0.4.0",
  "assets": [
    { "name": "notes.txt", "browser_download_url": "https://github.com/x/y/releases/download/v0.4.0/notes.txt" },
    { "name": "FlashSize-Setup-0.4.0.exe", "browser_download_url": "https://github.com/x/y/releases/download/v0.4.0/FlashSize-Setup-0.4.0.exe" }
  ],
  "body": "## What\u0027s new\r\n- Check for \"updates\" \ud83d\ude80\n"
}"###;
        let r = parse(json).unwrap();
        assert_eq!(r.version, "0.4.0");
        assert_eq!(r.page, "https://github.com/x/y/releases/tag/v0.4.0");
        assert_eq!(r.installer.as_ref().unwrap().1, "FlashSize-Setup-0.4.0.exe");
        assert_eq!(r.notes, "## What's new\r\n- Check for \"updates\" 🚀\n");
        let err = parse(r#"{"message":"Not Found"}"#).unwrap_err();
        assert_eq!(err, "Not Found");
    }
}
