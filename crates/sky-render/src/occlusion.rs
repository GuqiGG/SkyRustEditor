//! Non-blocking, conservative depth-query cache. Proxies never write depth/color.
use glam::{Mat4, Vec3};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlQuery, WebGlVertexArrayObject};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds { pub min: Vec3, pub max: Vec3 }
impl Bounds {
    pub fn expanded(min: Vec3, max: Vec3) -> Option<Self> {
        if !min.is_finite() || !max.is_finite() || min.cmpgt(max).any() { return None; }
        let pad = (max-min)*0.05 + Vec3::splat(0.05);
        Some(Self { min: min-pad, max: max+pad })
    }
    pub fn contains(self, other: Self) -> bool { self.min.cmple(other.min).all() && self.max.cmpge(other.max).all() }
    pub fn safe(self, vp: Mat4) -> bool {
        // Intersecting the near plane (or containing the eye) can clip away the
        // front of a closed proxy. Always draw these objects instead.
        self.corners().iter().all(|p| { let c=vp*p.extend(1.0); c.is_finite() && c.w>0.0 && c.z<c.w-0.00001 })
    }
    fn corners(self) -> [Vec3;8] { std::array::from_fn(|i| Vec3::new(if i&1==0 {self.min.x}else{self.max.x},if i&2==0{self.min.y}else{self.max.y},if i&4==0{self.min.z}else{self.max.z})) }
}
struct Entry { query: Option<WebGlQuery>, bounds: Option<Bounds>, pending: bool, hidden: bool, issued: u64 }
impl Default for Entry { fn default()->Self{Self{query:None,bounds:None,pending:false,hidden:false,issued:0}} }
pub(crate) struct Occlusion {
    key: Vec<u32>, entries: Vec<Entry>, frame: u64, issued: usize,
    vao: Option<WebGlVertexArrayObject>, buffer: Option<WebGlBuffer>,
}
impl Default for Occlusion { fn default()->Self{ Self{key:Vec::new(),entries:Vec::new(),frame:0,issued:0,vao:None,buffer:None} } }
impl Occlusion {
    pub fn invalidate(&mut self, gl:&GL) {
        for e in &mut self.entries { if let Some(q)=e.query.take(){gl.delete_query(Some(&q));} *e=Entry::default(); }
        self.key.clear();
    }
    pub fn begin(&mut self,gl:&GL,key:Vec<u32>,count:usize) {
        if self.key!=key { self.invalidate(gl); self.key=key; }
        self.entries.resize_with(count,Entry::default);
        self.frame=self.frame.wrapping_add(1); self.issued=0;
    }
    pub fn hidden(&self,index:usize,bounds:Bounds)->bool {
        self.entries.get(index).is_some_and(|e| e.hidden && e.bounds.is_some_and(|b|b.contains(bounds)))
    }
    pub fn test(&mut self,gl:&GL,index:usize,bounds:Bounds,vp:Mat4)->bool {
        if !bounds.safe(vp) { return false; }
        let frame=self.frame;
        let e=&mut self.entries[index];
        if e.bounds.is_some_and(|b|!b.contains(bounds)) { e.hidden=false; }
        if e.pending && gl.get_query_parameter(e.query.as_ref().unwrap(),GL::QUERY_RESULT_AVAILABLE).as_bool()==Some(true) {
            let result=gl.get_query_parameter(e.query.as_ref().unwrap(),GL::QUERY_RESULT);
            let visible=result.as_bool().or_else(||result.as_f64().map(|n|n!=0.0)).unwrap_or(true);
            e.pending=false; e.hidden=!visible && e.bounds.is_some_and(|b|b.contains(bounds));
        }
        let hidden=e.hidden && e.bounds.is_some_and(|b|b.contains(bounds));
        // Visible results are stable for this exact view/static occluder set.
        // Hidden bounds are rechecked occasionally so no busy GPU polling occurs.
        let due=e.bounds.is_none() || (hidden && frame.wrapping_sub(e.issued)>=60) || e.bounds.is_some_and(|b|!b.contains(bounds));
        if !e.pending && due && self.issued<64 {
            if e.query.is_none(){ e.query=gl.create_query(); }
            if e.query.is_some() {
                let query=e.query.as_ref().unwrap().clone();
                self.draw_proxy(gl,&query,bounds);
                let e=&mut self.entries[index];e.bounds=Some(bounds);e.pending=true;e.issued=frame;self.issued+=1;
            }
        }
        hidden
    }
    fn draw_proxy(&mut self,gl:&GL,q:&WebGlQuery,b:Bounds) {
        if self.vao.is_none(){self.vao=gl.create_vertex_array();self.buffer=gl.create_buffer();}
        if self.vao.is_none()||self.buffer.is_none(){return;}
        let corners=b.corners();
        const TRI:[usize;36]=[0,2,1,1,2,3,4,5,6,5,7,6,0,1,4,1,5,4,2,6,3,3,6,7,0,4,2,2,4,6,1,3,5,3,7,5];
        let mut vertices=[0f32;108];for(i,&j)in TRI.iter().enumerate(){vertices[i*3..i*3+3].copy_from_slice(&corners[j].to_array());}
        gl.bind_vertex_array(self.vao.as_ref());gl.bind_buffer(GL::ARRAY_BUFFER,self.buffer.as_ref());
        gl.buffer_data_with_array_buffer_view(GL::ARRAY_BUFFER,&js_sys::Float32Array::from(vertices.as_slice()),GL::STREAM_DRAW);
        gl.enable_vertex_attrib_array(0);gl.vertex_attrib_pointer_with_i32(0,3,GL::FLOAT,false,12,0);
        // Existing inspection shader, with an identity instance transform.
        for (loc,v) in [(2,[0.,1.,0.,0.]),(3,[0.;4]),(4,[0.;4]),(8,[1.,0.,0.,0.]),(9,[0.,1.,0.,0.]),(10,[0.,0.,1.,0.]),(11,[0.,0.,0.,1.]),(12,[0.;4])] {gl.disable_vertex_attrib_array(loc);gl.vertex_attrib4f(loc,v[0],v[1],v[2],v[3]);}
        gl.color_mask(false,false,false,false);gl.depth_mask(false);gl.disable(GL::CULL_FACE);
        gl.begin_query(GL::ANY_SAMPLES_PASSED_CONSERVATIVE,q);gl.draw_arrays(GL::TRIANGLES,0,36);gl.end_query(GL::ANY_SAMPLES_PASSED_CONSERVATIVE);
        gl.depth_mask(true);gl.color_mask(true,true,true,false);gl.bind_vertex_array(None);
    }
    pub fn free(&mut self,gl:&GL){self.invalidate(gl);gl.delete_vertex_array(self.vao.as_ref());gl.delete_buffer(self.buffer.as_ref());self.vao=None;self.buffer=None;}
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn bounds_are_conservative_and_reject_near_plane(){let b=Bounds::expanded(Vec3::new(-1.,-1.,-5.),Vec3::new(1.,1.,-4.)).unwrap();assert!(b.contains(Bounds{min:Vec3::new(-1.,-1.,-5.),max:Vec3::new(1.,1.,-4.)}));let vp=crate::camera::Camera::default().view_proj_reverse_gl();let near=Bounds::expanded(Vec3::splat(-1.),Vec3::splat(1.)).unwrap();assert!(!near.safe(Mat4::IDENTITY));assert!(vp.is_finite());assert!(Bounds::expanded(Vec3::NAN,Vec3::ONE).is_none());}
 #[test] fn moved_bounds_do_not_reuse_hidden_results(){let old=Bounds::expanded(Vec3::ZERO,Vec3::ONE).unwrap();assert!(old.contains(Bounds{min:Vec3::ZERO,max:Vec3::ONE}));assert!(!old.contains(Bounds{min:Vec3::splat(10.),max:Vec3::splat(11.)}));}
}
