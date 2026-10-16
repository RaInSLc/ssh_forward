use std::path::Path;

use ssh_forward_core::tunnel_log_path;
use ssh_forward_ssh::rotated_log_path;

const DIAGNOSTIC_LINE_LIMIT: usize = 200;
const LOG_TAIL_READ_BYTES: u64 = 64 * 1024;
const LOG_TAIL_WINDOW_GROWTH: u64 = 4;

pub(crate) fn read_log_tail(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut window = LOG_TAIL_READ_BYTES;
    loop {
        let start = len.saturating_sub(window);
        let mut reader = std::io::BufReader::new(&file);
        if start > 0 {
            use std::io::{Seek, SeekFrom};
            reader.seek(SeekFrom::Start(start)).ok()?;
        }
        let mut buffer = Vec::new();
        use std::io::Read;
        reader.read_to_end(&mut buffer).ok()?;
        let slice = if start > 0 {
            buffer
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(&buffer[..], |index| &buffer[index + 1..])
        } else {
            &buffer[..]
        };
        let content = String::from_utf8_lossy(slice);
        let lines: Vec<&str> = content.lines().collect();
        if start == 0 || lines.len() >= DIAGNOSTIC_LINE_LIMIT {
            return Some(lines[lines.len().saturating_sub(DIAGNOSTIC_LINE_LIMIT)..].join("\n"));
        }
        window = window.saturating_mul(LOG_TAIL_WINDOW_GROWTH);
    }
}

pub(crate) fn remove_tunnel_logs(config_path: &Path, tunnel_id: &str) {
    let path = tunnel_log_path(config_path, tunnel_id);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(rotated_log_path(&path));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ssh-forward-main-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_last_two_hundred_lines() {
        let dir = temp_dir("tail");
        let path = dir.join("tunnel.log");
        let content: String = (0..10_000).map(|i| format!("line-{i:04}\n")).collect();
        std::fs::write(&path, content).unwrap();
        let tail = read_log_tail(&path).unwrap();
        let lines: Vec<_> = tail.lines().collect();
        assert_eq!(lines.len(), DIAGNOSTIC_LINE_LIMIT);
        assert_eq!(lines.first(), Some(&"line-9800"));
        assert_eq!(lines.last(), Some(&"line-9999"));
    }

    #[test]
    fn removes_current_and_rotated_logs() {
        let dir = temp_dir("cleanup");
        let config = dir.join("config.json");
        let log = tunnel_log_path(&config, "tunnel-id");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, "current").unwrap();
        std::fs::write(rotated_log_path(&log), "rotated").unwrap();
        remove_tunnel_logs(&config, "tunnel-id");
        assert!(!log.exists());
        assert!(!rotated_log_path(&log).exists());
    }

    #[test]
    fn tail_does_not_split_multibyte_characters() {
        let dir = temp_dir("multibyte");
        let path = dir.join("tunnel.log");
        let content: String = (0..6000).map(|i| format!("日志-{i:04}\n")).collect();
        std::fs::write(&path, content).unwrap();
        let tail = read_log_tail(&path).unwrap();
        assert!(!tail.contains('\u{FFFD}'));
        assert_eq!(tail.lines().last(), Some("日志-5999"));
    }

    #[test]
    fn missing_log_has_no_tail() {
        assert!(read_log_tail(&temp_dir("missing").join("missing.log")).is_none());
    }
}
