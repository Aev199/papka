//! Explicit, read-only enumeration of the Windows network provider. No
//! address/port sweeps, credentials, mappings, or background LAN probing.
use std::{collections::BTreeMap, path::PathBuf, sync::atomic::AtomicBool};
#[cfg(windows)]
use std::sync::atomic::Ordering;

#[cfg_attr(not(windows), allow(dead_code))]
const MAX_SHARES: usize = 256;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_CONTAINERS: usize = 48;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub path: PathBuf,
    pub label: String,
}
#[derive(Default, Debug)]
pub struct Discovery {
    pub shares: Vec<Share>,
    /// The provider may expose only part of the network, even on success.
    pub limited: bool,
    pub errors: Vec<u32>,
}

/// Accept only a full UNC share (or subdirectory); never device namespace,
/// server-only name, relative paths or traversal segments.
pub fn unc_path(text: &str) -> Option<PathBuf> {
    let normalized = text.trim().trim_matches('"').replace('/', "\\");
    let tail = normalized.strip_prefix(r"\\")?;
    let segments: Vec<_> = tail.split('\\').collect();
    if segments.len() < 2 || segments[0].is_empty() || segments[1].is_empty() { return None; }
    if segments.iter().enumerate().any(|(i,segment)| {
        (segment.is_empty() && i+1 != segments.len()) || *segment == "." || *segment == ".."
            || segment.ends_with('.') || segment.ends_with(' ')
            || segment.chars().any(|c| c.is_control() || matches!(c,'?'|'*'|'<'|'>'|'|'|':'|'"'))
    }) { return None; }
    Some(PathBuf::from(normalized.trim_end_matches('\\')))
}
#[cfg_attr(not(windows), allow(dead_code))]
fn insert_share(out: &mut BTreeMap<String, Share>, remote: &str) {
    let Some(path) = unc_path(remote) else { return; };
    let label = path.to_string_lossy().to_string();
    out.entry(label.to_lowercase()).or_insert(Share { path, label });
}

#[cfg(windows)]
mod provider {
    use super::*;
    use std::{ffi::c_void, ptr};
    use windows_sys::Win32::{Foundation::HANDLE, NetworkManagement::WNet::{
        NETRESOURCEW, WNetOpenEnumW, WNetEnumResourceW, WNetCloseEnum,
        RESOURCE_CONNECTED, RESOURCE_REMEMBERED, RESOURCE_GLOBALNET, RESOURCETYPE_DISK,
        RESOURCEUSAGE_CONTAINER, RESOURCEUSAGE_CONNECTABLE,
    }};
    const MORE_DATA: u32 = 234;
    const NO_MORE_ITEMS: u32 = 259;
    struct Enumeration(HANDLE);
    impl Drop for Enumeration {
        fn drop(&mut self) { unsafe { WNetCloseEnum(self.0); } }
    }
    // Copy provider strings only while the parent enumeration buffer lives.
    fn read_string(raw: *const u16, buffer: &[u64]) -> Option<String> {
        if raw.is_null() { return None; }
        let base = buffer.as_ptr() as usize;
        let offset = (raw as usize).checked_sub(base)?;
        let bytes = buffer.len()*8;
        if offset >= bytes || offset % 2 != 0 { return None; }
        let available = ((bytes-offset)/2).min(32768);
        let slice = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>().add(offset).cast::<u16>(), available) };
        let len = slice.iter().position(|&c|c==0)?;
        Some(String::from_utf16_lossy(&slice[..len]))
    }
    struct Scan<'a> {
        shares: BTreeMap<String, Share>,
        cancel: &'a AtomicBool,
        errors: Vec<u32>,
        containers: usize,
        limited: bool,
    }
    impl Scan<'_> {
        fn stop(&mut self) -> bool {
            let stop = self.cancel.load(Ordering::Acquire) || self.shares.len() >= MAX_SHARES;
            if stop { self.limited = true; }
            stop
        }
        fn error(&mut self, status: u32) {
            if self.errors.len() < 16 && !self.errors.contains(&status) { self.errors.push(status); }
        }
        fn walk(&mut self, scope: u32, parent: *const NETRESOURCEW, depth: usize) {
            if self.stop() { return; }
            if self.containers >= MAX_CONTAINERS || depth > 4 { self.limited = true; return; }
            self.containers += 1;
            let mut handle: HANDLE = ptr::null_mut();
            let status = unsafe { WNetOpenEnumW(scope, RESOURCETYPE_DISK, 0, parent, &mut handle) };
            if status != 0 { self.error(status); return; }
            let handle = Enumeration(handle);
            // NETRESOURCEW is pointer-aligned; a Vec<u8> is not sufficient.
            let mut buffer = vec![0u64; 2048];
            for _ in 0..128 {
                if self.stop() { return; }
                let mut count = u32::MAX;
                let mut size = (buffer.len()*8) as u32;
                let status = unsafe { WNetEnumResourceW(handle.0, &mut count, buffer.as_mut_ptr().cast::<c_void>(), &mut size) };
                if status == NO_MORE_ITEMS { return; }
                if status == MORE_DATA {
                    if size > 1024*1024 { self.limited = true; return; }
                    let requested = (size as usize).div_ceil(8);
                    if requested <= buffer.len() { self.limited = true; return; }
                    buffer.resize(requested, 0);
                    continue;
                }
                if status != 0 { self.error(status); return; }
                if count == 0 { return; }
                if count as usize > buffer.len()*8/std::mem::size_of::<NETRESOURCEW>() {
                    self.limited = true; return;
                }
                let items = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<NETRESOURCEW>(), count as usize) };
                for item in items {
                    if self.stop() { return; }
                    if scope != RESOURCE_GLOBALNET || item.dwUsage & RESOURCEUSAGE_CONNECTABLE != 0 {
                        if let Some(remote) = read_string(item.lpRemoteName, &buffer) { insert_share(&mut self.shares,&remote); }
                    }
                    // Descend only into provider containers; never open a
                    // filesystem directory or enumerate files on a share.
                    if scope == RESOURCE_GLOBALNET && item.dwUsage & RESOURCEUSAGE_CONTAINER != 0 {
                        if self.containers < MAX_CONTAINERS && depth < 4 {
                            self.walk(scope, item as *const _, depth+1);
                        } else { self.limited = true; }
                    }
                }
            }
            self.limited = true;
        }
    }
    pub(super) fn discover(cancel: &AtomicBool) -> Discovery {
        let mut scan = Scan {shares:BTreeMap::new(),cancel,errors:Vec::new(),containers:0,limited:false};
        for scope in [RESOURCE_CONNECTED, RESOURCE_REMEMBERED, RESOURCE_GLOBALNET] {
            scan.walk(scope, ptr::null(), 0);
        }
        Discovery {shares:scan.shares.into_values().collect(), limited:scan.limited, errors:scan.errors}
    }
}
pub fn discover(cancel: &AtomicBool) -> Discovery {
    #[cfg(windows)]
    { provider::discover(cancel) }
    #[cfg(not(windows))]
    { let _ = cancel; Discovery::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn share_paths_exclude_devices_and_server_only_names() {
        for path in [r"\\server\share",r"\\fs.example\Project\folder", "//192.168.1.2/data/"] { assert!(unc_path(path).is_some(), "{path}"); }
        for path in [r"\\server",r"\\?\UNC\server\share",r"\\.\C$",r"\\server\share\..",r"\\server\share\file:stream","C:\\work"] { assert!(unc_path(path).is_none(),"{path}"); }
    }
    #[test]
    fn duplicates_are_case_insensitive_and_share_labels_preserve_original() {
        let mut shares=BTreeMap::new();
        insert_share(&mut shares,r"\\Server\Share");
        insert_share(&mut shares,r"\\server\share");
        insert_share(&mut shares,r"\\server\other");
        assert_eq!(shares.len(),2);
        assert!(shares.values().any(|s|s.label==r"\\Server\Share"));
    }
}
