//! Original deterministic workload; actual RenderBackend path, not SWF emulation.
use ruffle_render::{backend::RenderBackend,bitmap::{Bitmap,BitmapFormat,PixelRegion},commands::{CommandList,CommandHandler},matrix::Matrix,quality::StageQuality};
use wiiflash_gx::{GxRenderBackend,soft::SoftDevice,device::{GxDevice,GxVertex,DrawParams,AlignedBuf,Verts,verts_as_bytes}};
use wiiflash_memory_player::{heap_current,heap_peak,reset_heap_peak};
use std::time::Instant;
fn main(){
 let mut backend=GxRenderBackend::new(SoftDevice::new(1,1));
 let bitmap=backend.register_bitmap(Bitmap::new(1024,1024,BitmapFormat::Rgba,vec![0u8;1024*1024*4])).unwrap();
 let mut template=CommandList::new();for i in 0..100 {template.draw_rect(swf::Color{r:100,g:150,b:200,a:128},Matrix{a:3.0,d:4.0,tx:swf::Twips::from_pixels((i*7%1020)as f64),ty:swf::Twips::from_pixels((i*11%1020)as f64),..Matrix::IDENTITY});}
 let before=heap_current();reset_heap_peak();let start=Instant::now();let mut checksum=0u64;
 for _ in 0..30 {let sync=backend.render_offscreen(bitmap.clone(),template.clone(),StageQuality::High,PixelRegion{x_min:0,y_min:0,x_max:1024,y_max:1024}).unwrap();backend.resolve_sync_handle(sync,Box::new(|rgba,_|{checksum=rgba.iter().fold(0u64,|h,b|h.wrapping_mul(31).wrapping_add(*b as u64));})).unwrap();}
 println!("offscreen avg_us={} transient_peak_bytes={} checksum={}",start.elapsed().as_micros()/30,heap_peak()-before,checksum);
 let vertices=vec![GxVertex{x:0.,y:0.,rgba:[255;4]};3000];let mut buffer=AlignedBuf::new(vertices.len()*12).unwrap();buffer.as_mut_slice().copy_from_slice(verts_as_bytes(&vertices));let indices:Vec<u16>=(0..3000).collect();let mut dev=SoftDevice::new(1,1);let p=DrawParams::new([1.,0.,0.,1.,0.,0.]);
 let before=heap_current();reset_heap_peak();let start=Instant::now();for _ in 0..20000 {dev.draw(&p,Verts::Indexed{buf:&buffer,count:3000,idx:&indices,uni:None});}
 println!("indexed avg_ns={} transient_peak_bytes={}",start.elapsed().as_nanos()/20000,heap_peak()-before);
}
