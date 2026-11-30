#![cfg(feature="gc-types")]
use gc_arena::{Arena,Gc,Rootable};
#[test]
fn type_counts_are_bounded_exact_and_do_not_change_collection_state(){
 let mut a=Arena::<Rootable![Vec<Gc<'_,u64>>]>::new(|_|Vec::new());
 a.metrics().wiiflash_enable(true);gc_arena::metrics::type_counts::reset();
 a.mutate_root(|mc,r|for i in 0..100{r.push(Gc::new(mc,i));});
 let s=gc_arena::metrics::type_counts::snapshot();let e=s.entries.iter().find(|e|e.name=="u64").unwrap();assert_eq!((e.count,e.bytes),(100,800));assert_eq!(s.overflow_count,0);
 let counts=a.metrics().wiiflash_counters();assert_eq!(counts[0],100);assert_eq!(counts[1],800);
 a.collect_debt();assert_eq!(a.metrics().total_gc_count(),100);
 a.mutate_root(|_,r|r.clear());a.finish_cycle();a.finish_cycle();assert_eq!(a.metrics().total_gc_count(),0);
 gc_arena::metrics::type_counts::reset();assert!(gc_arena::metrics::type_counts::snapshot().entries.iter().all(|e|e.count==0));
}
#[test]
fn sixty_five_types_report_overflow_without_growing_table(){
 let a=Arena::<Rootable![()]>::new(|_|());a.metrics().wiiflash_enable(true);gc_arena::metrics::type_counts::reset();
 a.mutate(|mc,_|{macro_rules! allocate {($($n:expr),*)=>{$(let _=Gc::new(mc,[0u8;$n]);)*};}
 allocate!(1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63,64,65);});
 let s=gc_arena::metrics::type_counts::snapshot();assert_eq!(s.entries.len(),64);assert_eq!((s.overflow_count,s.overflow_bytes),(1,65));
 assert_eq!(s.entries.iter().map(|e|e.count).sum::<u64>(),64);
}

