//! Run with cargo run --release -p filemanager-core --example desktop_perf.
//! Timings exclude filesystem I/O and rendering. Assert semantics, not host speed.
use filemanager_core::{browser::Entry, selection, sort, transfer_access::{Access, conflicts}};
use std::time::Instant;
use std::hint::black_box;

fn measure(title: &str, mut f: impl FnMut() -> usize) {
    let expected = black_box(f());
    let mut samples = Vec::new();
    for _ in 0..21 {
        let now = Instant::now();
        assert_eq!(black_box(f()), expected);
        samples.push(now.elapsed().as_secs_f64() * 1000.);
    }
    samples.sort_by(f64::total_cmp);
    println!("PapkaPerf {title} rows={expected} median_ms={:.3} p95_ms={:.3}",samples[10],samples[19]);
}
fn main() {
    for n in [10_000,100_000] {
        let entries: Vec<_> = (0..n).map(|i| {
            let name = format!("Проект-{:06}-Разрез.dwg",i);
            Entry {path:name.clone().into(), name, hidden:i%17==0, size:i as u64,
                origin:None, is_directory:false, is_symlink:false, modified:None}
        }).collect();
        let spec = sort::SortSpec::default();
        let order = sort::sorted_indices(&entries,spec);
        let query = "97-РАЗ";
        let baseline = || selection::visible_indices(&entries,spec,false,query);
        let cached = || selection::filter_order(&entries,&order,false,query);
        let index = selection::NameIndex::build(&entries).unwrap();
        let indexed = || index.filter(&entries, &order, false, query);
        assert_eq!(cached(), indexed());
        measure(&format!("indexed_filter_{n}"), || indexed().len());
        let partial = selection::filter_order(&entries,&order,false,"97");
        let narrow = || selection::filter_order(&entries,&partial,false,query);
        assert_eq!(baseline(),cached());
        assert_eq!(baseline(),narrow());
        measure(&format!("narrow_filter_{n}"), || narrow().len());
        measure(&format!("sort_filter_{n}"), || baseline().len());
        measure(&format!("cached_filter_{n}"), || cached().len());
    }
    let batch = |root:&str| (0..5000).flat_map(|i| [
        Access {path:format!("shared/{i}").into(),write:false},
        Access {path:format!("{root}/{i}").into(),write:true}
    ]).collect::<Vec<_>>();
    let a=batch("out1");
    let mut b=batch("out2");
    assert!(!conflicts(&a,&b));
    measure("two_batches_5000",|| conflicts(&a,&b) as usize);
    b.last_mut().unwrap().path="out1/4999/child".into();
    assert!(conflicts(&a,&b));
}
