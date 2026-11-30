//! Differential grammar tests and allocation/time benchmark for Mission 9.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::hint::black_box;
use std::time::Instant;
use swf::avm1::{read::Reader, types::Action};
use ruffle_core::wiiflash_push::decode;
struct Counting;
static ALLOCS: AtomicUsize=AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self,l:Layout)->*mut u8 { ALLOCS.fetch_add(1,Relaxed); unsafe { System.alloc(l) } }
    unsafe fn dealloc(&self,p:*mut u8,l:Layout) { unsafe { System.dealloc(p,l) } }
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 { ALLOCS.fetch_add(1,Relaxed); unsafe { System.realloc(p,l,n) } }
}
#[global_allocator] static ALLOC:Counting=Counting;
fn record(body:&[u8])->Vec<u8> { let mut b=vec![0x96];b.extend_from_slice(&(body.len() as u16).to_le_bytes());b.extend_from_slice(body);b }
fn verify(bytes:&[u8]) -> bool {
    if let Some(d)=decode(bytes) {
        let mut r=Reader::new(bytes,7);
        let Action::Push(p)=r.read_action().expect("fast accepts only valid upstream records") else { panic!() };
        assert_eq!(d.len,p.values.len());
        for (a,b) in d.values[..d.len].iter().zip(&p.values) {
            use swf::avm1::types::Value;
            match (a,b) {
                (Value::Float(a),Value::Float(b))=>assert_eq!(a.to_bits(),b.to_bits()),
                (Value::Double(a),Value::Double(b))=>assert_eq!(a.to_bits(),b.to_bits()),
                _=>assert_eq!(a,b),
            }
        }
        assert_eq!(bytes.len()-r.get_ref().len(),d.consumed);
        true
    } else { false }
}
fn main() {
    let tokens:Vec<Vec<u8>>=vec![vec![0,b'a',b'b',0],vec![1,0,0,0x80,0x3f],vec![2],vec![3],vec![4,255],vec![5,255],
        vec![6,0,0,0xf0,0x3f,0,0,0,0],vec![7,255,255,255,255],vec![8,255],vec![9,255,255]];
    let mut accepted=0;
    for n in 0..=8 { for seed in 0..100 { let mut body=vec![];
        for i in 0..n { body.extend_from_slice(&tokens[(seed+i)%tokens.len()]); }
        let b=record(&body);accepted+=verify(&b) as usize;
        for end in 0..b.len() { assert!(decode(&b[..end]).is_none()); }
    }}
    for bits in [0u64,1,0x8000000000000000,0x7ff0000000000000,0x7ff8000000000042,0xfff8000000000001] {
        let mut body=vec![6];body.extend_from_slice(&bits.rotate_left(32).to_le_bytes());assert!(verify(&record(&body)));
    }
    for bits in [0u32,1,0x80000000,0x7f800000,0x7fc00042,0xffc00001] {
        let mut body=vec![1];body.extend_from_slice(&bits.to_le_bytes());assert!(verify(&record(&body)));
    }
    assert!(decode(&record(&[2;9])).is_none());
    assert!(decode(&record(&[255])).is_none());
    // Unknown types, irregular lengths and random bytes always fall back unless
    // they happen to form an exact, canonical Push (then compare to upstream).
    let mut seed=1u32;
    for len in 0..80 { for _ in 0..100 { let mut body=vec![0;len]; for v in &mut body {
        seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);*v=(seed>>24) as u8;
    } accepted+=verify(&record(&body)) as usize; }}
    println!("PASS: valid/malformed differential decoder checks; {accepted} accepted cases; >8 and unknown types fall back");
    for body in [vec![8,17],vec![4,1,8,17,7,7,0,0,0]] {
        let b=record(&body);let n=500_000;
        let a=ALLOCS.load(Relaxed);let t=Instant::now();
        for _ in 0..n { let mut r=Reader::new(black_box(&b),7);black_box(r.read_action().unwrap()); }
        let old=t.elapsed();let old_a=ALLOCS.load(Relaxed)-a;
        let a=ALLOCS.load(Relaxed);let t=Instant::now();
        for _ in 0..n { black_box(decode(black_box(&b)).unwrap()); }
        let new=t.elapsed();let new_a=ALLOCS.load(Relaxed)-a;
        assert_eq!(old_a,n);assert_eq!(new_a,0);
        println!("Push payload {} bytes: {n} records; upstream {} us / {old_a} allocations; inline {} us / {new_a} allocations",body.len(),old.as_micros(),new.as_micros());
    }
}
