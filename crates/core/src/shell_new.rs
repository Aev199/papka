//! Read-only Windows ShellNew discovery. No registry writes, executable
//! commands, COM handlers or fabricated empty Office/CAD documents.
use std::{io, path::PathBuf, sync::Arc};
use std::io::Read;

pub const MAX_TEMPLATE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub enum Template {
    Empty,
    Data(Arc<[u8]>),
    File(PathBuf),
}
#[derive(Clone, Debug)]
pub struct NewType {
    pub extension: String,
    pub label: String,
    pub template: Template,
}
impl NewType {
    pub fn suggested_name(&self) -> String {
        let name = format!("Новый документ{}", self.extension);
        if crate::operations::validate_leaf_name(&name).is_ok() { name } else { "Новый файл.txt".into() }
    }
    pub fn bytes(&self) -> io::Result<Arc<[u8]>> {
        match &self.template {
            Template::Empty => Ok(Arc::from([])),
            Template::Data(data) if data.len() <= MAX_TEMPLATE_BYTES => Ok(data.clone()),
            Template::Data(_) => Err(io::Error::other("Шаблон слишком велик")),
            Template::File(path) => {
                if crate::path_utils::is_network_path(path) {
                    return Err(io::Error::other("Сетевые шаблоны ShellNew не поддерживаются"));
                }
                crate::folder_copy::reject_link(path)?;
                let file = std::fs::File::open(path)?;
                if !file.metadata()?.is_file() { return Err(io::Error::other("Шаблон не является файлом")); }
                let mut data = Vec::new();
                file.take(MAX_TEMPLATE_BYTES as u64 + 1).read_to_end(&mut data)?;
                if data.len() > MAX_TEMPLATE_BYTES { return Err(io::Error::other("Шаблон слишком велик")); }
                Ok(data.into())
            }
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn extension_valid(ext: &str) -> bool {
    ext.starts_with('.') && ext.len() > 1 && ext.len() <= 32
        && ext[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !ext.eq_ignore_ascii_case(".txt")
}

#[cfg(windows)]
mod registry {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        RegEnumKeyExW, RegGetValueW, HKEY_CLASSES_ROOT, REG_BINARY, REG_SZ, REG_EXPAND_SZ, RRF_RT_ANY,
    };
    fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() }
    fn value(key: &str, name: Option<&str>) -> Option<(u32, Vec<u8>)> {
        let key = wide(key);
        let name = name.map(wide);
        let ptr = name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr());
        let mut ty = 0;
        let mut len = 0;
        let status = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), ptr, RRF_RT_ANY, &mut ty, std::ptr::null_mut(), &mut len) };
        if status != 0 || len as usize > MAX_TEMPLATE_BYTES { return None; }
        // Some NullFile values have zero bytes; preserve their presence.
        let mut bytes = vec![0u8; (len as usize).max(1)];
        let status = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), ptr, RRF_RT_ANY, &mut ty, bytes.as_mut_ptr().cast(), &mut len) };
        if status != 0 || len as usize > bytes.len() { return None; }
        bytes.truncate(len as usize);
        Some((ty, bytes))
    }
    fn string(key: &str, name: Option<&str>) -> Option<String> {
        let (ty, bytes) = value(key, name)?;
        if ty != REG_SZ && ty != REG_EXPAND_SZ { return None; }
        let utf16: Vec<_> = bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).take_while(|&c| c != 0).collect();
        String::from_utf16(&utf16).ok().filter(|s| !s.trim().is_empty())
    }
    fn template_file(name: &str) -> Option<PathBuf> {
        let path = PathBuf::from(name);
        let candidates = if path.is_absolute() { vec![path] } else {
            if path.components().count() != 1 || !matches!(path.components().next(), Some(std::path::Component::Normal(_))) { return None; }
            [("SystemRoot", "ShellNew"), ("APPDATA", "Microsoft\\Windows\\Templates"),
             ("ProgramData", "Microsoft\\Windows\\Templates")]
                .into_iter().filter_map(|(var, sub)| std::env::var_os(var).map(|root| PathBuf::from(root).join(sub).join(&path))).collect()
        };
        candidates.into_iter().find(|path| !crate::path_utils::is_network_path(path)
            && crate::folder_copy::reject_link(path).is_ok()
            && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_TEMPLATE_BYTES as u64))
    }
    fn read_template(key: &str) -> Option<Template> {
        if value(key, Some("Command")).is_some() || value(key, Some("Handler")).is_some() { return None; }
        if let Some(name) = string(key, Some("FileName")) {
            return template_file(&name).map(Template::File);
        }
        if let Some((ty, bytes)) = value(key, Some("Data")) {
            return (ty == REG_BINARY).then(|| Template::Data(bytes.into()));
        }
        value(key, Some("NullFile")).map(|_| Template::Empty)
    }
    fn extension(ext: String) -> Option<NewType> {
        let progid = string(&ext, None);
        let mut keys = vec![format!(r"{ext}\ShellNew")];
        if let Some(id) = progid.as_ref() {
            keys.push(format!(r"{ext}\{id}\ShellNew"));
        }
        let template = keys.iter().find_map(|key| read_template(key))?;
        let label = progid.as_ref().and_then(|id| string(id, None))
            .filter(|label| !label.starts_with('@') && label.chars().count() < 100)
            .unwrap_or_else(|| format!("Документ {}", ext.to_uppercase()));
        Some(NewType { extension: ext, label, template })
    }
    pub(super) fn discover() -> Vec<NewType> {
        let mut out = Vec::new();
        let mut cached_bytes = 0usize;
        // Registry enumeration only, on a background worker. Bound the scan
        // and menu size, even with unusually large installed class lists.
        for index in 0..100_000 {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let status = unsafe { RegEnumKeyExW(HKEY_CLASSES_ROOT, index, name.as_mut_ptr(), &mut len,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
            if status == 259 { break; } // ERROR_NO_MORE_ITEMS
            if status != 0 { continue; }
            let Ok(ext) = String::from_utf16(&name[..len as usize]) else { continue };
            if !extension_valid(&ext) { continue; }
            if let Some(item) = extension(ext) {
                let bytes = match &item.template { Template::Data(data) => data.len(), _ => 0 };
                if cached_bytes.saturating_add(bytes) <= 32 * 1024 * 1024 {
                    cached_bytes += bytes;
                    out.push(item);
                }
            }
            if out.len() >= 128 { break; }
        }
        out.sort_by(|a,b| crate::sort::natural_cmp(&a.label, &b.label).then_with(|| a.extension.cmp(&b.extension)));
        out.dedup_by(|a,b| a.extension.eq_ignore_ascii_case(&b.extension));
        out
    }
}
pub fn discover() -> Vec<NewType> {
    #[cfg(windows)]
    { registry::discover() }
    #[cfg(not(windows))]
    { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extensions_are_single_safe_suffixes() {
        for ext in [".docx", ".dwg", ".xlsx"] { assert!(extension_valid(ext)); }
        for ext in [".txt", ".", ".foo\\bar", ".x:stream", ".a.b", "docx"] { assert!(!extension_valid(ext)); }
    }
    #[test]
    fn binary_and_file_templates_preserve_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("template");
        std::fs::write(&file, [0, 255, 17]).unwrap();
        let mut ty = NewType { extension: ".test".into(), label: "Test".into(), template: Template::File(file) };
        assert_eq!(&*ty.bytes().unwrap(), &[0,255,17]);
        ty.template = Template::Data(Arc::from([7, 8]));
        assert_eq!(&*ty.bytes().unwrap(), &[7,8]);
    }
}
