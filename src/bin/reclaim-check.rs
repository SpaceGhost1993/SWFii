//! PC-only post-workload reclamation probe. Forced cycles are not production GC policy.
use wiiflash_memory_player as g;
use wiiflash_gx::soft::SoftDevice;
use std::time::{Instant,Duration};
fn main(){std::thread::Builder::new().stack_size(4<<20).spawn(run).unwrap().join().unwrap();}
fn run(){
 let a:Vec<String>=std::env::args().collect();g::diag::install(None);
 ruffle_core::wiiflash_profile::set_bench_time(Some(0));
 let data=std::fs::read(&a[1]).unwrap();let path=std::path::Path::new(&a[1]);
 let url=g::movie_url(&format!("sd:/wiiflash/games/{}",path.file_name().unwrap().to_string_lossy()));
 let (movie,info)=g::parse_movie(&data,url.clone()).unwrap();
 let mut built=g::build_player(SoftDevice::new(640,480),movie,Box::new(g::storage::SdStorage::new(&a[2])),None,true,&url,"sd:/wiiflash/games",path.parent().unwrap().to_path_buf());
 let player=built.player.clone();let mut input=g::InputState::default();let controls=g::controls::Controls::default();let start=Instant::now();let mut point=None;let mut held=0;
 for frame in 1..=240 {
  ruffle_core::wiiflash_profile::set_bench_time(Some((((frame-1)as f64*1000.0/info.fps).round())as u32));
  if frame==60{point=Some((320.,390.));}if frame==62{held=g::controls::bit::A;}if frame==100{point=Some((380.,320.));}if frame==120{held=0;}
  {let mut p=player.lock().unwrap();input.update(&mut p,&controls,held,point,start+Duration::from_millis(frame*25));g::run_frame(&mut p);g::render(&mut p);}
  built.run_loads();
 }
 {let mut p=player.lock().unwrap();println!("before cycles: live={} heap={}",p.wiiflash_gc_count(),g::heap_current());
  for cycle in 1..=4{p.wiiflash_finish_gc_cycle();println!("cycle {}: live={} heap={}",cycle,p.wiiflash_gc_count(),g::heap_current());}
 }
 drop(built);drop(player);ruffle_core::shape_cache::clear();println!("after unload heap={}",g::heap_current());
}
