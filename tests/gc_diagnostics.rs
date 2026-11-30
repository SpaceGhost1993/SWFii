use gc_arena::{Arena, Collect, Gc, GcWeak, Rootable};

fn exercise(enabled: bool) -> Vec<(usize, u64, usize)> {
    let mut arena = Arena::<Rootable![Vec<Gc<'_, u64>>]>::new(|_| Vec::new());
    arena.metrics().wiiflash_enable(enabled);
    let mut states = Vec::new();
    for step in 0..100 {
        arena.mutate_root(|mc, root| {
            for n in 0..40 { root.push(Gc::new(mc, n)); }
            if step % 3 == 0 { root.drain(..root.len()/2); }
        });
        arena.collect_debt();
        states.push((arena.metrics().total_gc_count(), arena.metrics().allocation_debt().to_bits(), arena.collection_phase() as usize));
    }
    if enabled { assert!(arena.metrics().wiiflash_counters()[0] >= 4000); }
    else { assert_eq!(arena.metrics().wiiflash_counters(), [0;8]); }
    arena.mutate_root(|_, root| root.clear());
    arena.finish_cycle();
    arena.finish_cycle();
    assert_eq!(arena.metrics().total_gc_count(),0);
    states
}

#[test]
fn counters_do_not_change_collection_pacing_or_reachability() {
    assert_eq!(exercise(false),exercise(true));
}

#[derive(Collect)]
#[collect(no_drop)]
struct Root<'gc> { strong: Option<Gc<'gc,u64>>, weak: Option<GcWeak<'gc,u64>> }

#[test]
fn weak_reference_drop_and_free_still_follow_original_collector() {
    let mut arena=Arena::<Rootable![Root<'_>]>::new(|mc|{
        let value=Gc::new(mc,123u64);
        Root{strong:Some(value),weak:Some(Gc::downgrade(value))}
    });
    arena.metrics().wiiflash_enable(true);
    arena.finish_cycle();
    arena.mutate(|mc,r|assert_eq!(*r.weak.unwrap().upgrade(mc).unwrap(),123));
    arena.mutate_root(|_,r|r.strong=None);
    arena.finish_cycle();
    arena.mutate(|mc,r|assert!(r.weak.unwrap().upgrade(mc).is_none()));
    arena.mutate_root(|_,r|r.weak=None);
    arena.finish_cycle();
    arena.finish_cycle();
    assert_eq!(arena.metrics().total_gc_count(),0);
    let counts=arena.metrics().wiiflash_counters();
    assert!(counts[5]>0 && counts[6]>0 && counts[7]>0);
}
