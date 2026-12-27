//! Read/write footprints for whole copy/move batches. Paths include directory trees.
use std::path::{Path,PathBuf};
#[derive(Clone,Debug)]
pub struct Access { pub path:PathBuf,pub write:bool }
impl Access {
    pub fn new(path:&Path,write:bool)->Self {
        let normalized=crate::path_utils::normalize_extended_path(path);
        let normalized=crate::path_utils::network_path(&normalized).unwrap_or(normalized);
        let path=if cfg!(windows){PathBuf::from(normalized.to_string_lossy().to_lowercase())}else{normalized};
        Self{path:path.components().collect(),write}
    }
}
pub fn conflicts(a:&[Access],b:&[Access])->bool {
    if a.len().min(b.len()) < 8 || a.len().saturating_mul(b.len()) <= 1024 {
        return pairwise(a,b);
    }
    // Every conflict has a writer. Check both directions, including
    // the case where the writer is a descendant of the reader.
    fn overlaps(writers: &[Access], other: &[Access]) -> bool {
        let paths: std::collections::HashSet<&Path> = other.iter().map(|x| x.path.as_path()).collect();
        let parents: std::collections::HashSet<&Path> = other.iter()
            .flat_map(|x| x.path.ancestors().skip(1)).collect();
        writers.iter().filter(|x| x.write).any(|x|
            parents.contains(x.path.as_path()) || x.path.ancestors().any(|p| paths.contains(p)))
    }
    overlaps(a,b) || overlaps(b,a)
}
fn pairwise(a:&[Access],b:&[Access])->bool {
    a.iter().any(|a|b.iter().any(|b|(a.write||b.write)
        &&(a.path.starts_with(&b.path)||b.path.starts_with(&a.path))))
}
pub fn transfer(sources:&[PathBuf],target:&Path,copy:bool,numbered:bool)->Vec<Access> {
    // Resolve the mapped destination once per batch. Do not retain a
    // drive mapping between jobs. Source paths may belong to other shares.
    let destination = Access::new(target,true);
    let mut accesses=Vec::with_capacity(sources.len()*2+usize::from(numbered));
    // Siblings share a parent. Resolve its drive mapping once for this
    // scheduling pass; never keep it across removable drive changes.
    let mut parents = std::collections::HashMap::new();
    for source in sources {
        let access = if cfg!(windows) && let (Some(parent),Some(name)) = (source.parent(),source.file_name()) {
            let base = parents.entry(parent).or_insert_with(|| Access::new(parent,false).path);
            Access { path:base.join(name.to_string_lossy().to_lowercase()), write:!copy }
        } else { Access::new(source,!copy) };
        accesses.push(access);
        let name = source.file_name().unwrap_or_default();
        let path = if cfg!(windows) {
            destination.path.join(name.to_string_lossy().to_lowercase())
        } else { destination.path.join(name) };
        accesses.push(Access {path,write:true});
    }
    // Numbered names are allocated by the executor; reserve their directory.
    if numbered {accesses.push(destination);}
    accesses
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_preserves_destination_keys() {
        let target = Path::new("out");
        let input = [PathBuf::from("in/Отчёт.DWG"), PathBuf::from("more/B.txt")];
        let batch = transfer(&input,target,true,true);
        for (i, item) in input.iter().enumerate() {
            let single = Access::new(&target.join(item.file_name().unwrap()),true);
            assert_eq!(batch[2*i+1].path,single.path);
            assert_eq!(batch[2*i].path,Access::new(item,false).path);
            assert!(!batch[2*i].write);
        }
        assert_eq!(batch.last().unwrap().path,Access::new(target,true).path);
    }
    #[test]
    fn indexed_matches_pairwise_with_shared_readers_and_nested_writes() {
        let mut a:Vec<_> = (0..64).map(|i| Access{path:format!("a/{i}").into(),write:false}).collect();
        let b=a.clone();
        for path in ["other", "a/20/sub", "a", "a/30", "a/300"] {
            a[0]=Access{path:path.into(),write:true};
            assert_eq!(conflicts(&a,&b),pairwise(&a,&b));
            assert_eq!(conflicts(&b,&a),pairwise(&b,&a));
        }
    }
    fn a(path:&str,write:bool)->Access {Access::new(Path::new(path),write)}
    #[test] fn independent_targets_and_shared_readers_can_run_together() {
        assert!(!conflicts(&[a("/src/a",false),a("/one/a",true)],&[a("/src/a",false),a("/two/a",true)]));
        assert!(!conflicts(&[a("/dst/a",true)],&[a("/dst/ab",true)]));
    }
    #[test] fn moves_destinations_and_ancestor_trees_are_exclusive() {
        assert!(conflicts(&[a("/src",true)],&[a("/src/a",false)]));
        assert!(conflicts(&[a("/dst/a",true)],&[a("/dst/a/child",true)]));
        let sources=vec![PathBuf::from("/src/a")];
        let numbered=transfer(&sources,Path::new("/dst"),true,true);
        assert!(conflicts(&numbered,&[a("/dst/a (2)",true)]));
    }
    #[cfg(windows)]
    #[test] fn windows_prefix_case_and_separators_do_not_bypass_locks() {
        assert!(conflicts(&[a(r"\\?\C:\Work\DIR",true)],&[a("c:/work/dir/file",false)]));
        assert!(conflicts(&[a(r"\\?\UNC\srv\share\Dir",true)],&[a(r"\\SRV\SHARE\dir\file",false)]));
    }
}
