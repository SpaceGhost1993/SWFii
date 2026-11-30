//! Measures only portable mapping overhead, not Wii performance.
use wiiflash_memory_player::{gamepad::*,heap_current};
fn main(){
 let mut p=Profile::default();p.set_preset(2);p.map[0]=Binding{keys:[225,4,7,0],mouse:1};
 let mut m=Mapper::default();m.virtual_pointer=true;let mut mux=EventMux::default();
 let mut samples=Vec::with_capacity(5);let before=heap_current();
 for _ in 0..5 {
  let start=std::time::Instant::now();
  for i in 0..200_000 {let s=Snapshot{connected:true,held:if i%2==0 {3}else{0},axes:[0.8,-0.8,0.7,0.3]};
   std::hint::black_box(&mut m).update(std::hint::black_box(&p),s,None,1.0/60.0,1.0,(640.0,480.0),|e|mux.event(0,e,|e|{std::hint::black_box(e);}));
  }samples.push(start.elapsed().as_nanos()as f64/200_000.0);
 }
 println!("PC mapper+mux ns/update: {:?}; live heap delta {} bytes; sizes profile={} mapper={} mux={}",samples,heap_current()as isize-before as isize,std::mem::size_of::<Profile>(),std::mem::size_of::<Mapper>(),std::mem::size_of::<EventMux>());
}
