// Downloads the official Stockfish (Windows build with runtime CPU dispatch).

use std::io::{Read, Write};
use std::time::Duration;

pub const STOCKFISH_URL: &str = "https://github.com/official-stockfish/Stockfish/releases/latest/download/stockfish-windows-x86-64-universal.zip";

/// Downloads the zip, extracts the engine into `dest_dir/stockfish.exe` and returns its path.
pub fn download_stockfish(dest_dir: &str, progress: impl Fn(u64, u64)) -> Result<String, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60)).build();
    let resp = agent.get(STOCKFISH_URL).call().map_err(|e| e.to_string())?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let tmp = format!("{}/_stockfish_download.zip", dest_dir);
    {
        let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut r = resp.into_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let (mut done, mut since) = (0u64, 0u64);
        loop {
            let n = r.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            since += n as u64;
            if since >= 512 * 1024 {
                since = 0;
                progress(done, total);
            }
        }
        progress(done, total.max(done));
    }
    let path = extract_exe(&tmp, dest_dir);
    let _ = std::fs::remove_file(&tmp);
    path
}

fn extract_exe(zip_path: &str, dest_dir: &str) -> Result<String, String> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let name = e.name().to_lowercase();
        if name.ends_with(".exe") && name.contains("stockfish") {
            let dest = format!("{}/stockfish.exe", dest_dir);
            let mut out = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut out).map_err(|e| e.to_string())?;
            return Ok(dest);
        }
    }
    Err("no engine inside the download".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_the_exe_from_a_zip() {
        let dir = std::env::temp_dir().join(format!("cfp-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zp = dir.join("t.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            z.start_file("stockfish/readme.md", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"x").unwrap();
            z.start_file("stockfish/stockfish-windows-x86-64-universal.exe", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"MZfake").unwrap();
            z.finish().unwrap();
        }
        let p = extract_exe(zp.to_str().unwrap(), dir.to_str().unwrap()).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"MZfake");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
