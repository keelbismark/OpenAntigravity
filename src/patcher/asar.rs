use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

/// ASAR header JSON is normally a few megabytes at most.
const MAX_HEADER: usize = 32 * 1024 * 1024;
/// A larger `package.json` is not an Antigravity package metadata file.
const MAX_PACKAGE: usize = 4 * 1024 * 1024;

/// Archive entries that hold the IDE main-process code.
pub const IDE_ENTRIES: [&str; 3] = [
    "out/main.js",
    "out/vs/code/electron-main/main.js",
    "main.js",
];

/// Call anchor present only in IDE tier-gate scripts.
const IDE_ANCHOR: &[u8] = b"resetIsTierGCPTos()";

/// One JavaScript entry inside an ASAR archive with its byte span and integrity flag.
#[derive(Debug, Clone)]
pub struct Script {
    pub name: String,
    pub range: Range<usize>,
    pub integrity: bool,
}

/// Parsed asar header: the file tree plus the offset where the data section starts.
struct AsarHeader {
    tree: serde_json::Value,
    base_offset: u64,
}

fn parse_header_layout(prefix: &[u8; 16], file_len: u64) -> Option<(usize, u64)> {
    if u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) != 4 {
        return None;
    }
    let header_size = u32::from_le_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]);
    let header_string_size =
        u32::from_le_bytes([prefix[12], prefix[13], prefix[14], prefix[15]]) as usize;
    let base_offset = u64::from(header_size).checked_add(8)?;
    if header_string_size > MAX_HEADER
        || base_offset > file_len
        || 16u64.checked_add(header_string_size as u64)? > base_offset
    {
        return None;
    }
    Some((header_string_size, base_offset))
}

fn read_header(file: &mut File) -> Option<AsarHeader> {
    let file_len = file.metadata().ok()?.len();
    let mut prefix = [0u8; 16];
    file.read_exact(&mut prefix).ok()?;
    let (header_string_size, base_offset) = parse_header_layout(&prefix, file_len)?;

    let mut header_bytes = vec![0u8; header_string_size];
    file.read_exact(&mut header_bytes).ok()?;

    let header_json = String::from_utf8(header_bytes).ok()?;
    let tree: serde_json::Value = serde_json::from_str(&header_json).ok()?;
    tree.get("files")?;

    Some(AsarHeader { tree, base_offset })
}

fn parse_header_from_slice(data: &[u8]) -> Result<AsarHeader, String> {
    let prefix: [u8; 16] = data
        .get(..16)
        .ok_or_else(|| "усечённый ASAR-архив".to_owned())?
        .try_into()
        .map_err(|_| "усечённый ASAR-архив".to_owned())?;
    let (header_string_size, base_offset) = parse_header_layout(&prefix, data.len() as u64)
        .ok_or_else(|| "некорректный заголовок ASAR".to_owned())?;
    let json_bytes = data
        .get(16..16 + header_string_size)
        .ok_or_else(|| "усечённый заголовок ASAR".to_owned())?;
    let tree: serde_json::Value = serde_json::from_slice(json_bytes)
        .map_err(|_| "некорректный JSON в заголовке ASAR".to_owned())?;
    if tree.get("files").is_none() {
        return Err("в заголовке ASAR отсутствует таблица files".to_owned());
    }
    Ok(AsarHeader { tree, base_offset })
}

fn lookup_entry<'a>(tree: &'a serde_json::Value, rel_path: &str) -> Option<&'a serde_json::Value> {
    let mut node = tree;
    for part in rel_path.split('/') {
        node = node.get("files")?.get(part)?;
    }
    Some(node)
}

fn content_range(
    node: &serde_json::Value,
    base_offset: u64,
    total_len: u64,
) -> Result<Range<usize>, String> {
    if node.get("files").is_some()
        || node.get("unpacked").and_then(|u| u.as_bool()) == Some(true)
        || node.get("link").is_some()
    {
        return Err("запись ASAR является директорией, ссылкой или распакована".to_owned());
    }
    let size = node
        .get("size")
        .and_then(|s| s.as_u64())
        .ok_or_else(|| "у записи ASAR отсутствует size".to_owned())?;
    let offset = node
        .get("offset")
        .and_then(|o| o.as_u64().or_else(|| o.as_str().and_then(|s| s.parse().ok())))
        .ok_or_else(|| "у записи ASAR отсутствует offset".to_owned())?;
    let start = base_offset
        .checked_add(offset)
        .ok_or_else(|| "переполнение смещения ASAR".to_owned())?;
    let end = start
        .checked_add(size)
        .filter(|end| *end <= total_len)
        .ok_or_else(|| "запись ASAR выходит за пределы архива".to_owned())?;
    let start = usize::try_from(start).map_err(|_| "смещение ASAR вне usize".to_owned())?;
    let end = usize::try_from(end).map_err(|_| "конец записи ASAR вне usize".to_owned())?;
    Ok(start..end)
}

/// Reads a single file out of an asar archive without unpacking it.
/// `rel_path` uses forward slashes, e.g. "dist/main.js".
pub fn read_asar_entry(app_asar: &Path, rel_path: &str) -> Option<Vec<u8>> {
    let mut file = File::open(app_asar).ok()?;
    let file_len = file.metadata().ok()?.len();
    let header = read_header(&mut file)?;
    let node = lookup_entry(&header.tree, rel_path)?;
    let range = content_range(node, header.base_offset, file_len).ok()?;
    file.seek(SeekFrom::Start(range.start as u64)).ok()?;
    let mut buf = vec![0u8; range.len()];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn normalize_main(raw: &str) -> Option<String> {
    let mut path = raw.trim().replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_owned();
    }
    if path.is_empty()
        || path.starts_with('/')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(path)
}

fn main_candidates(main: String) -> Vec<String> {
    let mut candidates = vec![main.clone()];
    let has_script_ext = Path::new(&main)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["js", "cjs", "mjs"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        });
    if !has_script_ext {
        candidates.push(format!("{main}.js"));
    }
    candidates
}

fn dynamic_names(tree: &serde_json::Value, package: Option<&serde_json::Value>) -> Vec<String> {
    let mut names = Vec::new();
    let Some(main) = package
        .and_then(|pkg| pkg.get("main").and_then(|v| v.as_str()))
        .and_then(normalize_main)
    else {
        return names;
    };
    for candidate in main_candidates(main) {
        if lookup_entry(tree, &candidate).is_some() && !names.contains(&candidate) {
            names.push(candidate);
        }
    }
    names
}

fn entry_names(tree: &serde_json::Value, package: Option<&serde_json::Value>) -> Vec<String> {
    let mut names = dynamic_names(tree, package);
    for name in IDE_ENTRIES {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// Returns `Some(true)` when the archive holds a known IDE main-process entry
/// (or a `package.json` `main` script containing `resetIsTierGCPTos()`).
#[allow(dead_code)]
pub fn has_ide_entry(app_asar: &Path) -> Option<bool> {
    let mut file = File::open(app_asar).ok()?;
    let file_len = file.metadata().ok()?.len();
    let header = read_header(&mut file)?;
    if IDE_ENTRIES
        .iter()
        .any(|name| lookup_entry(&header.tree, name).is_some())
    {
        return Some(true);
    }
    let package = lookup_entry(&header.tree, "package.json")
        .and_then(|node| content_range(node, header.base_offset, file_len).ok())
        .filter(|range| range.len() <= MAX_PACKAGE)
        .and_then(|range| {
            file.seek(SeekFrom::Start(range.start as u64)).ok()?;
            let mut bytes = vec![0u8; range.len()];
            file.read_exact(&mut bytes).ok()?;
            serde_json::from_slice::<serde_json::Value>(&bytes).ok()
        });
    let dynamic = dynamic_names(&header.tree, package.as_ref());
    if dynamic.is_empty() {
        return Some(false);
    }
    Some(dynamic.iter().any(|name| {
        lookup_entry(&header.tree, name)
            .and_then(|node| content_range(node, header.base_offset, file_len).ok())
            .is_some_and(|range| {
                if file.seek(SeekFrom::Start(range.start as u64)).is_err() {
                    return false;
                }
                let mut bytes = vec![0u8; range.len()];
                file.read_exact(&mut bytes).is_ok()
                    && memchr::memmem::find(&bytes, IDE_ANCHOR).is_some()
            })
    }))
}

/// Lists IDE main-process JavaScript entries inside an in-memory ASAR buffer,
/// along with their byte ranges and whether each carries `integrity` metadata.
pub fn ide_scripts(data: &[u8]) -> Result<Vec<Script>, String> {
    let header = parse_header_from_slice(data)?;
    let package = lookup_entry(&header.tree, "package.json")
        .and_then(|node| content_range(node, header.base_offset, data.len() as u64).ok())
        .filter(|range| range.len() <= MAX_PACKAGE)
        .and_then(|range| data.get(range))
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok());
    let mut scripts = BTreeMap::new();
    for name in entry_names(&header.tree, package.as_ref()) {
        let Some(node) = lookup_entry(&header.tree, &name) else {
            continue;
        };
        let range = content_range(node, header.base_offset, data.len() as u64)?;
        scripts.insert(
            name.clone(),
            Script {
                name,
                range,
                integrity: node.get("integrity").is_some(),
            },
        );
    }
    Ok(scripts.into_values().collect())
}

fn extract_entry(
    file: &mut File,
    base_offset: u64,
    entry: &serde_json::Value,
    current_path: &Path,
) -> Result<(), std::io::Error> {
    if let Some(files) = entry.get("files") {
        if let Some(obj) = files.as_object() {
            for (name, child) in obj {
                let next_path = current_path.join(name);
                extract_entry(file, base_offset, child, &next_path)?;
            }
        }
        return Ok(());
    }

    let size = entry.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
    let offset_str = entry.get("offset").and_then(|o| o.as_str()).unwrap_or("0");
    let offset = offset_str.parse::<u64>().unwrap_or(0);
    let unpacked = entry
        .get("unpacked")
        .and_then(|u| u.as_bool())
        .unwrap_or(false);

    if let Some(parent) = current_path.parent() {
        fs::create_dir_all(parent)?;
    }

    if !unpacked {
        file.seek(SeekFrom::Start(base_offset + offset))?;
        let mut out_file = File::create(current_path)?;
        let mut remaining = size;
        let mut buffer = [0u8; 65536];
        while remaining > 0 {
            let to_read = std::cmp::min(remaining, buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..to_read])?;
            out_file.write_all(&buffer[..to_read])?;
            remaining -= to_read as u64;
        }
    }
    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dest_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_all(&entry.path(), &dest_path)?;
        } else {
            fs::copy(entry.path(), &dest_path)?;
        }
    }
    Ok(())
}

/// Unpacks app.asar into app_dir and renames the archive to app.asar.bak.
/// Electron prefers resources/app over resources/app.asar, so a half-finished
/// extraction would leave a broken install - on any error the partial output is
/// removed and the archive is left untouched.
pub fn extract_asar(app_asar: &Path, app_dir: &Path) -> bool {
    if !app_asar.exists() || app_dir.exists() {
        return true;
    }

    let mut file = match File::open(app_asar) {
        Ok(f) => f,
        Err(_) => return false,
    };

    let header = match read_header(&mut file) {
        Some(h) => h,
        None => return false,
    };

    if extract_entry(&mut file, header.base_offset, &header.tree, app_dir).is_err() {
        let _ = fs::remove_dir_all(app_dir);
        return false;
    }

    let asar_unpacked_path = app_asar.with_extension("asar.unpacked");
    if asar_unpacked_path.is_dir() && copy_dir_all(&asar_unpacked_path, app_dir).is_err() {
        let _ = fs::remove_dir_all(app_dir);
        return false;
    }

    drop(file);

    let bak = app_asar.with_extension("asar.bak");
    if fs::rename(app_asar, bak).is_err() {
        let _ = fs::remove_dir_all(app_dir);
        return false;
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn build_asar(json: &str, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let json_bytes = json.as_bytes();
        let padded_len = (json_bytes.len() + 3) & !3;
        let payload_header_size = 8 + padded_len;
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&(payload_header_size as u32).to_le_bytes());
        out.extend_from_slice(&((4 + padded_len) as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(json_bytes);
        out.resize(out.len() + (padded_len - json_bytes.len()), 0);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn ide_scripts_reports_integrity_and_dynamic_main() {
        let script = b"resetIsTierGCPTos(), this.isGoogleInternal;";
        let pkg = b"{\"main\":\"./custom/entry\"}";
        let mut body = Vec::new();
        body.extend_from_slice(pkg);
        body.extend_from_slice(script);
        let json = format!(
            "{{\"files\":{{\"package.json\":{{\"size\":{},\"offset\":\"0\"}},\"custom\":{{\"files\":{{\"entry.js\":{{\"size\":{},\"offset\":\"{}\",\"integrity\":{{\"algorithm\":\"SHA256\"}}}}}}}}}}}}",
            pkg.len(),
            script.len(),
            pkg.len()
        );
        let archive = build_asar(&json, &body);
        let found = ide_scripts(&archive).expect("scripts");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "custom/entry.js");
        assert!(found[0].integrity);
        assert_eq!(&archive[found[0].range.clone()], script);
    }

    #[test]
    fn normalize_main_rejects_traversal_and_absolute_paths() {
        assert_eq!(normalize_main("./out/main.js").as_deref(), Some("out/main.js"));
        assert!(normalize_main("../evil.js").is_none());
        assert!(normalize_main("/abs/main.js").is_none());
        assert!(normalize_main("").is_none());
    }

    fn installed_asar() -> Option<std::path::PathBuf> {
        let local = env::var("LOCALAPPDATA").ok()?;
        let p = Path::new(&local)
            .join("Programs")
            .join("Antigravity")
            .join("resources")
            .join("app.asar");
        p.exists().then_some(p)
    }

    #[test]
    fn reads_a_file_out_of_the_archive_without_unpacking() {
        let Some(asar) = installed_asar() else { return };
        let pkg = read_asar_entry(&asar, "package.json").expect("package.json in app.asar");
        let text = String::from_utf8(pkg).expect("utf-8");
        assert!(text.contains("\"name\": \"antigravity\""), "got: {}", text);

        let main = read_asar_entry(&asar, "dist/main.js").expect("dist/main.js in app.asar");
        assert!(!main.is_empty());
    }

    #[test]
    fn missing_entries_return_none() {
        let Some(asar) = installed_asar() else { return };
        assert!(read_asar_entry(&asar, "dist/does-not-exist.js").is_none());
        assert!(read_asar_entry(&asar, "dist").is_none());
    }
}
