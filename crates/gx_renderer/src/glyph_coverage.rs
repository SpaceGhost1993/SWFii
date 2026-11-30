//! Exact triangle/pixel intersection area. No heap allocation or sample grid:
//! subpixel stems cannot disappear merely by falling between sample centres.
pub(crate) fn pixel_area(triangle: [[f32;2];3], x:f32, y:f32)->f32 {
    let mut poly=[[0.;2];8];
    for i in 0..3 {poly[i]=[triangle[i][0]-x,triangle[i][1]-y];}
    let mut n=3;
    for (axis,bound,lower) in [(0,0.,true),(0,1.,false),(1,0.,true),(1,1.,false)] {
        if n==0 {return 0.;}
        let mut out=[[0.;2];8];let mut len=0;
        let mut a=poly[n-1];let inside=|p:[f32;2]| if lower {p[axis]>=bound} else {p[axis]<=bound};
        for &b in &poly[..n] {
            if inside(a)!=inside(b) {
                let t=(bound-a[axis])/(b[axis]-a[axis]);
                out[len]=[a[0]+t*(b[0]-a[0]),a[1]+t*(b[1]-a[1])];len+=1;
            }
            if inside(b) {out[len]=b;len+=1;}
            a=b;
        }
        poly=out;n=len;
    }
    if n<3 {return 0.;}
    let mut area=0.;let mut a=poly[n-1];
    for &b in &poly[..n] {area+=a[0]*b[1]-a[1]*b[0];a=b;}
    (area.abs()*0.5).clamp(0.,1.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_area_preserves_winding_subpixel_and_shared_diagonal() {
        let t=[[0.,0.],[1.,0.],[0.,1.]];
        assert!((pixel_area(t,0.,0.)-0.5).abs()<1e-6);
        assert_eq!(pixel_area(t,2.,0.),0.);
        assert!((pixel_area([t[2],t[1],t[0]],0.,0.)-0.5).abs()<1e-6);
        for phase in 0..100 {
            let a=phase as f32/100.;let b=a+0.1;
            let tris=[[[a,0.],[b,0.],[b,1.]],[[a,0.],[b,1.],[a,1.]]];
            let area:f32=tris.into_iter().map(|t|pixel_area(t,0.,0.)+pixel_area(t,1.,0.)).sum();
            assert!((area-0.1).abs()<1e-5,"phase {phase}: {area}");
        }
    }
}
