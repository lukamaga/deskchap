//! Pet discovery and validation (Codex pet format, sprite versions 1 and 2).

use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const CELL_W: u32 = 192;
pub const CELL_H: u32 = 208;
pub const COLUMNS: u32 = 8;
/// Sprite sheets bigger than this are refused, so a bad file cannot eat memory.
const MAX_SHEET_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PET_JSON_BYTES: u64 = 64 * 1024;
/// Enough of a PNG or WebP file for `imagesize` to read the image size.
const SHEET_HEAD_BYTES: u64 = 4096;

/// The pets that ship with Deskchap, built into the binary. Each is used when no
/// folder has a pet with its id, for example when the Windows exe runs without
/// its resources folder. Chap, the first one, is the default.
struct Builtin {
    id: &'static str,
    json: &'static str,
    sheet: &'static [u8],
}

const BUILTINS: [Builtin; 6] = [
    Builtin {
        id: "chap",
        json: include_str!("../../../pets/chap/pet.json"),
        sheet: include_bytes!("../../../pets/chap/spritesheet.webp"),
    },
    Builtin {
        id: "tama",
        json: include_str!("../../../pets/tama/pet.json"),
        sheet: include_bytes!("../../../pets/tama/spritesheet.webp"),
    },
    Builtin {
        id: "pip",
        json: include_str!("../../../pets/pip/pet.json"),
        sheet: include_bytes!("../../../pets/pip/spritesheet.webp"),
    },
    Builtin {
        id: "puff",
        json: include_str!("../../../pets/puff/pet.json"),
        sheet: include_bytes!("../../../pets/puff/spritesheet.webp"),
    },
    Builtin {
        id: "byte",
        json: include_str!("../../../pets/byte/pet.json"),
        sheet: include_bytes!("../../../pets/byte/spritesheet.webp"),
    },
    Builtin {
        id: "smoky",
        json: include_str!("../../../pets/smoky/pet.json"),
        sheet: include_bytes!("../../../pets/smoky/spritesheet.webp"),
    },
];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PetInfo {
    pub id: String,
    pub display_name: String,
    pub description: String,
    /// 1 or 2.
    pub version: u32,
    /// 9 for version 1, 11 for version 2.
    pub rows: u32,
    pub pixel_art: bool,
    /// `deskchap`, `codex` or `bundled`.
    pub source: &'static str,
    #[serde(skip)]
    pub sheet: PathBuf,
    /// The sheet is `BUILTIN_SHEET`, not a file.
    #[serde(skip)]
    pub builtin: bool,
}

pub fn rows_for_version(version: u32) -> Option<u32> {
    match version {
        1 => Some(9),
        2 => Some(11),
        _ => None,
    }
}

/// A path from `pet.json` must stay inside the pet folder.
fn safe_relative(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn has_sheet_ext(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("webp" | "png"))
}

/// Reads a regular file of at most `cap` bytes, or with `head` only its first
/// `cap` bytes. Devices, FIFOs and folders are refused, also behind a symlink.
fn read_file(path: &Path, cap: u64, head: bool) -> Result<Vec<u8>, String> {
    // Checked before opening too: opening a FIFO waits for a writer.
    if !std::fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err("not a regular file".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("not a regular file".into());
    }
    let mut buf = Vec::new();
    file.take(if head { cap } else { cap + 1 }).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > cap {
        return Err(format!("bigger than {cap} bytes"));
    }
    Ok(buf)
}

/// Loads and validates one pet folder. The version is accepted only when
/// `spriteVersionNumber` and the image size agree.
pub fn load_pet(dir: &Path, source: &'static str) -> Result<PetInfo, String> {
    let bytes = read_file(&dir.join("pet.json"), MAX_PET_JSON_BYTES, false).map_err(|e| format!("pet.json: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("pet.json: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("pet.json: {e}"))?;
    if !v.is_object() {
        return Err("pet.json is not an object".into());
    }
    let folder = dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let sheet = match v.get("spritesheetPath").and_then(Value::as_str) {
        Some(p) if !safe_relative(p) => return Err(format!("bad spritesheetPath {p}")),
        Some(p) => dir.join(p),
        None => {
            let webp = dir.join("spritesheet.webp");
            if webp.is_file() {
                webp
            } else {
                dir.join("spritesheet.png")
            }
        }
    };
    if !has_sheet_ext(&sheet) {
        return Err("sprite sheet must be .webp or .png".into());
    }
    let head = read_file(&sheet, SHEET_HEAD_BYTES, true).map_err(|e| format!("{}: {e}", sheet.display()))?;
    // Refused here too, so an oversized sheet is skipped and reported instead of listed but never drawn.
    if std::fs::metadata(&sheet).map(|m| m.len()).unwrap_or(0) > MAX_SHEET_BYTES {
        return Err(format!("{}: bigger than {MAX_SHEET_BYTES} bytes", sheet.display()));
    }
    let size = imagesize::blob_size(&head).map_err(|e| format!("{}: {e}", sheet.display()))?;
    pet_info(&v, folder, source, sheet, (size.width as u32, size.height as u32))
}

/// The pet from a parsed `pet.json` and the size of its sprite sheet.
fn pet_info(
    v: &Value,
    folder: String,
    source: &'static str,
    sheet: PathBuf,
    (w, h): (u32, u32),
) -> Result<PetInfo, String> {
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(folder);
    if id.is_empty() {
        return Err("pet has no id".into());
    }
    let version = match v.get("spriteVersionNumber") {
        None | Some(Value::Null) => 1,
        Some(n) => n.as_u64().map(|n| n as u32).ok_or("spriteVersionNumber is not a number")?,
    };
    let rows = rows_for_version(version).ok_or_else(|| format!("unknown spriteVersionNumber {version}"))?;
    if w != CELL_W * COLUMNS || h != CELL_H * rows {
        return Err(format!("sprite sheet is {w}x{h}, version {version} needs {}x{}", CELL_W * COLUMNS, CELL_H * rows));
    }
    let text_field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let display_name = Some(text_field("displayName")).filter(|s| !s.is_empty()).unwrap_or_else(|| id.clone());
    Ok(PetInfo {
        id,
        display_name,
        description: text_field("description"),
        version,
        rows,
        pixel_art: v.get("pixelArt").and_then(Value::as_bool).unwrap_or(false),
        source,
        sheet,
        builtin: false,
    })
}

fn builtin(b: &Builtin) -> Result<PetInfo, String> {
    let v: Value = serde_json::from_str(b.json).map_err(|e| e.to_string())?;
    let size = imagesize::blob_size(b.sheet).map_err(|e| e.to_string())?;
    let mut pet = pet_info(&v, b.id.into(), "bundled", PathBuf::new(), (size.width as u32, size.height as u32))?;
    pet.builtin = true;
    Ok(pet)
}

/// Adds each built-in pet that no folder had a pet with the same id for.
pub fn add_builtin(pets: &mut Vec<PetInfo>) {
    for b in &BUILTINS {
        if pets.iter().any(|p| p.id == b.id) {
            continue;
        }
        match builtin(b) {
            Ok(p) => pets.push(p),
            Err(e) => eprintln!("deskchap: built-in pet {}: {e}", b.id),
        }
    }
}

/// Scans the roots in priority order. Inside a root, folders are sorted by name.
/// The first pet with a given id wins. Invalid pets are skipped and reported in
/// the second list.
pub fn discover(roots: &[(PathBuf, &'static str)]) -> (Vec<PetInfo>, Vec<String>) {
    let mut out: Vec<PetInfo> = Vec::new();
    let mut errors = Vec::new();
    for (root, source) in roots {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            match load_pet(&dir, source) {
                Ok(p) if !out.iter().any(|q| q.id == p.id) => out.push(p),
                Ok(_) => {}
                Err(e) => errors.push(format!("{}: {e}", dir.display())),
            }
        }
    }
    (out, errors)
}

/// The configured pet, else the first user pet, else the first Codex pet, else `chap`,
/// else whatever was found.
pub fn select<'a>(pets: &'a [PetInfo], configured: &str) -> Option<&'a PetInfo> {
    let configured = configured.trim();
    if !configured.is_empty() {
        if let Some(p) = pets.iter().find(|p| p.id == configured) {
            return Some(p);
        }
    }
    pets.iter()
        .find(|p| p.source == "deskchap")
        .or_else(|| pets.iter().find(|p| p.source == "codex"))
        .or_else(|| pets.iter().find(|p| p.id == "chap"))
        .or_else(|| pets.first())
}

/// The sprite sheet as a `data:` URL for the webview.
pub fn atlas_data_url(pet: &PetInfo) -> Result<String, String> {
    let bytes = if pet.builtin {
        BUILTINS.iter().find(|b| b.id == pet.id).ok_or("unknown built-in pet")?.sheet.to_vec()
    } else {
        read_file(&pet.sheet, MAX_SHEET_BYTES, false).map_err(|e| format!("sprite sheet: {e}"))?
    };
    let is_png = bytes.starts_with(b"\x89PNG");
    let mime = if is_png { "image/png" } else { "image/webp" };
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Just enough of a PNG for `imagesize`: signature and IHDR.
    fn fake_png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("deskchap-pets-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn make_pet(root: &Path, folder: &str, json: &str, sheet: &str, w: u32, h: u32) -> PathBuf {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pet.json"), json).unwrap();
        std::fs::write(dir.join(sheet), fake_png(w, h)).unwrap();
        dir
    }

    #[test]
    fn validates_version_and_size_together() {
        let t = tmp("validate");
        let v1 = make_pet(&t.0, "one", r#"{"id":"one","displayName":"One"}"#, "spritesheet.png", 1536, 1872);
        let p = load_pet(&v1, "deskchap").unwrap();
        assert_eq!((p.version, p.rows, p.display_name.as_str(), p.pixel_art), (1, 9, "One", false));

        let v2 = make_pet(
            &t.0,
            "two",
            r#"{"id":"two","spriteVersionNumber":2,"spritesheetPath":"art/sheet.png","pixelArt":true}"#,
            "unused.png",
            1,
            1,
        );
        std::fs::create_dir_all(v2.join("art")).unwrap();
        std::fs::write(v2.join("art/sheet.png"), fake_png(1536, 2288)).unwrap();
        let p = load_pet(&v2, "codex").unwrap();
        assert_eq!((p.version, p.rows, p.pixel_art, p.display_name.as_str()), (2, 11, true, "two"));

        // Version says 2 but the image is version 1 size, and the other way round.
        let bad = make_pet(&t.0, "bad", r#"{"spriteVersionNumber":2}"#, "spritesheet.png", 1536, 1872);
        assert!(load_pet(&bad, "deskchap").is_err());
        let bad = make_pet(&t.0, "bad2", r#"{}"#, "spritesheet.png", 1536, 2288);
        assert!(load_pet(&bad, "deskchap").is_err());
        let bad = make_pet(&t.0, "bad3", r#"{"spriteVersionNumber":3}"#, "spritesheet.png", 1536, 2496);
        assert!(load_pet(&bad, "deskchap").is_err());
        let bad = make_pet(&t.0, "bad4", r#"{"spritesheetPath":"../one/spritesheet.png"}"#, "x.png", 1, 1);
        assert!(load_pet(&bad, "deskchap").is_err());
        let bad = make_pet(&t.0, "bad5", r#"{"spritesheetPath":"sheet.gif"}"#, "sheet.gif", 1536, 1872);
        assert!(load_pet(&bad, "deskchap").is_err());
        let bad = make_pet(&t.0, "bad6", "[]", "spritesheet.png", 1536, 1872);
        assert!(load_pet(&bad, "deskchap").is_err());
        // Folder name is the id when pet.json has none.
        let p = load_pet(&make_pet(&t.0, "noid", "{}", "spritesheet.png", 1536, 1872), "bundled").unwrap();
        assert_eq!(p.id, "noid");
    }

    #[test]
    fn discovery_order_and_selection() {
        let t = tmp("discover");
        let user = t.0.join("user");
        let codex = t.0.join("codex");
        let bundled = t.0.join("bundled");
        make_pet(&user, "zeta", r#"{"id":"zeta"}"#, "spritesheet.png", 1536, 1872);
        make_pet(&user, "alpha", r#"{"id":"alpha"}"#, "spritesheet.png", 1536, 1872);
        make_pet(&codex, "alpha", r#"{"id":"alpha","displayName":"Codex alpha"}"#, "spritesheet.png", 1536, 1872);
        make_pet(&codex, "cody", r#"{"id":"cody"}"#, "spritesheet.png", 1536, 1872);
        make_pet(&bundled, "chap", r#"{"id":"chap","spriteVersionNumber":2}"#, "spritesheet.png", 1536, 2288);
        make_pet(&bundled, "broken", r#"{"id":"broken"}"#, "spritesheet.png", 10, 10);
        let roots = vec![(user.clone(), "deskchap"), (codex.clone(), "codex"), (bundled.clone(), "bundled")];
        let (pets, errors) = discover(&roots);
        assert_eq!(errors.len(), 1);
        let ids: Vec<&str> = pets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["alpha", "zeta", "cody", "chap"]);
        assert_eq!(pets[0].source, "deskchap");

        assert_eq!(select(&pets, "cody").unwrap().id, "cody");
        assert_eq!(select(&pets, "missing").unwrap().id, "alpha");
        assert_eq!(select(&pets, "").unwrap().id, "alpha");
        let no_user: Vec<PetInfo> = pets.iter().filter(|p| p.source != "deskchap").cloned().collect();
        assert_eq!(select(&no_user, "").unwrap().id, "cody");
        let only_bundled: Vec<PetInfo> = pets.iter().filter(|p| p.source == "bundled").cloned().collect();
        assert_eq!(select(&only_bundled, "").unwrap().id, "chap");
        assert!(select(&[], "").is_none());

        let url = atlas_data_url(&pets[3]).unwrap();
        assert!(url.starts_with("data:image/png;base64,iVBOR"));
    }

    #[test]
    fn builtin_pets() {
        let mut pets = Vec::new();
        add_builtin(&mut pets);
        let ids: Vec<&str> = pets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["chap", "tama", "pip", "puff", "byte", "smoky"]);
        for p in &pets {
            assert_eq!(
                (p.version, p.rows, p.source, p.builtin, p.pixel_art),
                (2, 11, "bundled", true, true),
                "{}",
                p.id
            );
            assert!(atlas_data_url(p).unwrap().starts_with("data:image/webp;base64,UklGR"), "{}", p.id);
        }
        assert_eq!(select(&pets, "").unwrap().id, "chap", "Chap is the default");

        add_builtin(&mut pets);
        assert_eq!(pets.len(), 6, "only pets no folder had");
        let mut with_folder_pip = vec![PetInfo { builtin: false, ..pets[2].clone() }];
        add_builtin(&mut with_folder_pip);
        assert_eq!(with_folder_pip.iter().filter(|p| p.id == "pip").count(), 1);
        assert!(!with_folder_pip[0].builtin, "a folder pet wins over the built-in one");
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_refused() {
        let t = tmp("special");
        let dir = t.0.join("zero");
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join("pet.json")).unwrap();
        assert!(load_pet(&dir, "deskchap").unwrap_err().contains("not a regular file"));

        let big = make_pet(&t.0, "big", "{}", "spritesheet.png", 1536, 1872);
        std::fs::write(big.join("pet.json"), format!("{{\"description\":\"{}\"}}", "x".repeat(70 * 1024))).unwrap();
        assert!(load_pet(&big, "deskchap").unwrap_err().contains("bigger than"));

        let dev = make_pet(&t.0, "dev", "{}", "spritesheet.png", 1536, 1872);
        std::fs::remove_file(dev.join("spritesheet.png")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dev.join("spritesheet.png")).unwrap();
        assert!(load_pet(&dev, "deskchap").is_err());
        let mut p = load_pet(&make_pet(&t.0, "ok", "{}", "spritesheet.png", 1536, 1872), "deskchap").unwrap();
        p.sheet = PathBuf::from("/dev/zero");
        assert!(atlas_data_url(&p).is_err());
    }
}
