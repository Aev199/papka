//! Bounded reflow for sorting, filtering and small changes to a directory.
use std::{collections::HashMap,sync::Arc,time::{Duration,Instant}};
use filemanager_core::browser::Listing;
use crate::row_motion::Row;
const SPAN:Duration=crate::motion::ITEM_REFLOW;
const LIMIT:usize=5000;
#[derive(Clone,Copy)]
struct Place {top:f32,opacity:f32}
pub(crate) struct ListMotion {
    pub listing:Arc<Listing>,order:Vec<usize>,from:HashMap<usize,Place>,started:Instant,total:f32,
}
impl ListMotion {
    pub fn new(listing:Arc<Listing>,before:&[usize],after:&[usize],old:Option<&Self>,now:Instant)->Option<Self>{
        if before==after || before.len().max(after.len())>LIMIT {return None;}
        let previous=old.filter(|m|Arc::ptr_eq(&m.listing,&listing));
        let places=previous.map(|m|m.geometry(now));
        let total=places.as_ref().map_or(before.len()as f32,|(_,total)|*total);
        let shown:HashMap<_,_>=places.map(|(rows,_)|rows.into_iter().map(|r|(r.index,Place{top:r.top,opacity:r.opacity})).collect())
            .unwrap_or_else(||before.iter().enumerate().map(|(p,&i)|(i,Place{top:p as f32,opacity:1.})).collect());
        let from=after.iter().enumerate().map(|(p,&i)|{
            let mut place=shown.get(&i).copied().unwrap_or(Place{top:p as f32,opacity:0.});
            // Distant rows settle directly instead of crossing or blanking the entire viewport.
            if (place.top-p as f32).abs()>12. {place=Place{top:p as f32,opacity:1.};}
            (i,place)
        }).collect();
        Some(Self{listing,order:after.to_vec(),from,started:now,total})
    }
    /// A scan can assign different indices to every path. Only a confirmed
    /// rename connects two different paths. Never infer that from a row index.
    pub fn refresh(previous: &Listing, before: &[usize], listing: Arc<Listing>, after: &[usize],
        rename: Option<&(std::path::PathBuf, std::path::PathBuf)>, old: Option<&Self>, now: Instant) -> Option<Self> {
        if previous.truncated || listing.truncated || before.len().max(after.len()) > LIMIT || after.is_empty() {
            return None;
        }
        let path = |index: usize| &previous.entries[index].path;
        let same = before.len() == after.len() && before.iter().zip(after)
            .all(|(&i, &j)| path(i) == &listing.entries[j].path);
        let active = old.filter(|m| std::ptr::eq(m.listing.as_ref(), previous) && m.matches(before) && m.active(now));
        if same {
            // F5 and watcher echoes keep the original deadline, even if a
            // directory enumeration assigned new indices in the meantime.
            let old = active?;
            let from = before.iter().zip(after).map(|(&i, &j)| (j, old.from[&i])).collect();
            return Some(Self { listing, order: after.to_vec(), from, started: old.started, total: old.total });
        }
        let previous_rows = active.map(|m| m.geometry(now));
        let mut places = HashMap::with_capacity(before.len());
        for (pos, &index) in before.iter().enumerate() {
            let source = path(index);
            let key = rename.filter(|(from, _)| from == source).map_or(source, |(_, to)| to);
            let shown = previous_rows.as_ref().map_or(Place { top: pos as f32, opacity: 1. }, |(rows, _)| {
                Place { top: rows[pos].top, opacity: rows[pos].opacity }
            });
            places.insert(key, shown);
        }
        let mut added = 0;
        let mut from = HashMap::with_capacity(after.len());
        for (pos, &index) in after.iter().enumerate() {
            let top = pos as f32;
            let place = match places.remove(&listing.entries[index].path) {
                Some(place) if (place.top - top).abs() <= 12. => place,
                Some(_) => Place { top, opacity: 1. },
                None => { added += 1; Place { top, opacity: 0. } }
            };
            from.insert(index, place);
        }
        // Match the watcher's burst policy. Bulk syncs must not light up a
        // screen of fresh rows or disrupt the virtualized scroll position.
        if added + places.len() > 50 { return None; }
        let total = previous_rows.map_or(before.len() as f32, |(_, height)| height);
        Some(Self { listing, order: after.to_vec(), from, started: now, total })
    }

    pub fn active(&self,now:Instant)->bool{now.saturating_duration_since(self.started)<crate::motion_policy::diagnostic_span(SPAN)}
    pub fn matches(&self,order:&[usize])->bool{self.order==order}
    pub fn geometry(&self,now:Instant)->(Vec<Row>,f32){
        let t=(now.saturating_duration_since(self.started).as_secs_f32()/crate::motion_policy::diagnostic_span(SPAN).as_secs_f32()).clamp(0.,1.);let t=crate::motion::ease_out_fraction(t);
        let rows=self.order.iter().enumerate().map(|(p,&index)|{
            let from=self.from[&index];Row{index,top:from.top+(p as f32-from.top)*t,height:1.,opacity:from.opacity+(1.-from.opacity)*t,position:Some(p)}
        }).collect();
        (rows,self.total+(self.order.len()as f32-self.total)*t)
    }
}
#[cfg(test)]mod tests{
    use super::*;
    fn listing()->Arc<Listing>{Arc::new(Listing{entries:vec![],truncated:false})}
    fn files(names: &[&str]) -> Arc<Listing> {
        Arc::new(Listing { truncated: false, entries: names.iter().map(|&name| filemanager_core::browser::Entry {
            name: name.into(), path: name.into(), size: 1, hidden: false, is_directory: false,
            is_symlink: false, origin: None, modified: None,
        }).collect() })
    }
    #[test]
    fn rename_uses_path_and_watcher_echo_keeps_deadline_with_new_indices() {
        let now = Instant::now();
        let old = files(&["a", "b", "c"]);
        let changed = files(&["b", "c", "z"]);
        let echo = files(&["z", "c", "b"]);
        let rename = ("a".into(), "z".into());
        let motion = ListMotion::refresh(&old, &[0,1,2], changed.clone(), &[0,1,2], Some(&rename), None, now).unwrap();
        assert_eq!(motion.geometry(now).0[2].top, 0.);
        let mid = now + SPAN / 2;
        let next = ListMotion::refresh(&changed, &[0,1,2], echo.clone(), &[2,1,0], None, Some(&motion), mid).unwrap();
        assert_eq!(next.geometry(mid).0[2].top, motion.geometry(mid).0[2].top);
        assert!(!next.active(now + SPAN));
        assert!(ListMotion::refresh(&changed, &[0,1,2], echo, &[2,1,0], None, None, now).is_none());
    }
    #[test]
    fn creation_and_deletion_do_not_reuse_another_files_position() {
        let now = Instant::now();
        let old = files(&["a", "c"]);
        let new = files(&["a", "b", "c"]);
        let create = ListMotion::refresh(&old, &[0,1], new.clone(), &[0,1,2], None, None, now).unwrap();
        assert_eq!(create.geometry(now).0[1].opacity, 0.);
        assert_eq!(create.geometry(now).0[2].top, 1.);
        let delete = ListMotion::refresh(&new, &[0,1,2], old.clone(), &[0,1], None, None, now).unwrap();
        assert_eq!(delete.geometry(now).0[1].top, 2.);
        assert_eq!(delete.geometry(now + SPAN).0[1].top, 1.);
        let names = (0..128).map(|n| n.to_string()).collect::<Vec<_>>();
        let many = files(&names.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(ListMotion::refresh(&old, &[0,1], many, &(0..128).collect::<Vec<_>>(), None, None, now).is_none());
    }
    #[test]fn sorting_retargets_from_current_positions_and_finishes_in_logical_order(){
        let now=Instant::now();let l=listing();let m=ListMotion::new(l.clone(),&[0,1,2],&[2,0,1],None,now).unwrap();
        assert_eq!(m.geometry(now).0[0].top,2.);
        let mid=now+SPAN/2;let before=m.geometry(mid);let next=ListMotion::new(l,&[2,0,1],&[1,2,0],Some(&m),mid).unwrap();
        for row in next.geometry(mid).0 {let previous=before.0.iter().find(|r|r.index==row.index).unwrap();assert_eq!(row.top,previous.top);}
        for(p,row)in next.geometry(mid+SPAN).0.iter().enumerate(){assert_eq!(row.top,p as f32);assert_eq!(row.position,Some(p));assert_eq!(row.opacity,1.);}
        assert!(!next.active(mid+SPAN));
    }
    #[test]fn reversing_a_large_list_never_blanks_distant_rows(){
        let now=Instant::now();let before=(0..100).collect::<Vec<_>>();let after=(0..100).rev().collect::<Vec<_>>();
        let m=ListMotion::new(listing(),&before,&after,None,now).unwrap();let rows=m.geometry(now).0;
        assert_eq!(rows[0].top,0.);assert_eq!(rows[0].opacity,1.);
        assert_eq!(rows[50].top,49.);assert_eq!(rows[50].opacity,1.);
    }
    #[test]fn filtering_keeps_file_identity_and_bounds_retained_work(){
        let now=Instant::now();let l=listing();let m=ListMotion::new(l.clone(),&[0,1,2,3],&[1,3],None,now).unwrap();
        let (rows,total)=m.geometry(now);assert_eq!(total,4.);assert_eq!(rows[1].index,3);assert_eq!(rows[1].top,3.);
        assert_eq!(m.geometry(now+SPAN).1,2.);
        assert!(ListMotion::new(l.clone(),&[0],&[0],None,now).is_none());
        assert!(ListMotion::new(l,&vec![0;LIMIT+1],&[0],None,now).is_none());
    }
}
