// Dependency-free, loss-aware import boundary. Geometry remains in source coordinates (Y up).
const MAX_BYTES = 64 * 1024 * 1024;
const MAX_VERTICES = 1_000_000;
const fail = message => { throw new Error(`模型导入: ${message}`); };
const check = (condition, message) => { if (!condition) fail(message); };
const finite = (array, n, label) => {
  check(Array.isArray(array) && array.length === n && array.every(Number.isFinite), `${label} 无效`);
  return array;
};
const pathKey = value => value.replace(/\\/g, '/').replace(/^\.\//, '');
function relative(base, uri) {
  check(typeof uri === 'string' && !/^[a-z]+:|^\/|[?#]/i.test(uri), `不支持外部 URI: ${uri}`);
  let decoded; try { decoded = decodeURIComponent(uri); } catch { fail('URI 编码无效'); }
  const parts = base.split('/').slice(0, -1);
  for (const part of pathKey(decoded).split('/')) {
    if (part === '.' || !part) continue;
    if (part === '..') { check(parts.length, '资源路径越界'); parts.pop(); } else parts.push(part);
  }
  return parts.join('/');
}
const identity = () => [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1];
function multiply(a,b) { return Array.from({length:16}, (_,i) => { const c=i>>2,r=i%4; let v=0; for(let k=0;k<4;k++) v+=a[k*4+r]*b[c*4+k]; return v; }); }
function matrix(node) {
  check(!(node.matrix && (node.translation || node.rotation || node.scale)), 'node 同时具有 matrix/TRS');
  if (node.matrix) return finite(node.matrix,16,'matrix');
  const [x,y,z,w] = finite(node.rotation ?? [0,0,0,1],4,'rotation');
  check(Math.abs(x*x+y*y+z*z+w*w-1)<1e-3,'rotation 必须为单位四元数');
  const [sx,sy,sz] = finite(node.scale ?? [1,1,1],3,'scale');
  const [tx,ty,tz] = finite(node.translation ?? [0,0,0],3,'translation');
  return [(1-2*y*y-2*z*z)*sx,(2*x*y+2*z*w)*sx,(2*x*z-2*y*w)*sx,0,(2*x*y-2*z*w)*sy,(1-2*x*x-2*z*z)*sy,(2*y*z+2*x*w)*sy,0,(2*x*z+2*y*w)*sz,(2*y*z-2*x*w)*sz,(1-2*x*x-2*y*y)*sz,0,tx,ty,tz,1];
}
function generatedNormals(positions,indices) {
  const normals = positions.map(()=>[0,0,0]);
  for(let i=0;i<indices.length;i+=3) {
    const [ai,bi,ci]=indices.slice(i,i+3), a=positions[ai],b=positions[bi],c=positions[ci];
    const u=b.map((v,k)=>v-a[k]),v=c.map((v,k)=>v-a[k]);
    const n=[u[1]*v[2]-u[2]*v[1],u[2]*v[0]-u[0]*v[2],u[0]*v[1]-u[1]*v[0]];
    for(const index of [ai,bi,ci]) for(let k=0;k<3;k++) normals[index][k]+=n[k];
  }
  return normals.map(n=>{const length=Math.hypot(...n); return length ? n.map(v=>v/length) : [0,1,0];});
}
function primitive(positions,normals,uvs,indices,material,transform=identity()) {
  check(positions.length>0 && positions.length<=MAX_VERTICES,'顶点数量超限或为空');
  positions.forEach(p=>{finite(p,3,'position');check(p.every(v=>Math.abs(v)<=1e6),'顶点坐标越界');});
  check(indices.length>0 && indices.length%3===0 && indices.every(i=>Number.isSafeInteger(i)&&i>=0&&i<positions.length),'三角形索引无效');
  // Missing glTF normals mean flat shading, so split shared corners before generating normals.
  if(!normals) {if(uvs)uvs=indices.map(i=>uvs[i]);positions=indices.map(i=>positions[i]);indices=indices.map((_,i)=>i);}
  check(positions.length<=MAX_VERTICES,'补齐平面法线后的顶点数量超限');
  check(!normals || normals.length===positions.length,'法线数量不匹配');
  check(!uvs || uvs.length===positions.length,'UV 数量不匹配');
  normals?.forEach(n=>{finite(n,3,'normal');check(Math.hypot(...n)>1e-8,'normal 不能为零');}); uvs?.forEach(uv=>finite(uv,2,'uv'));
  finite(transform,16,'node transform');check(transform.every(v=>Math.abs(v)<=1e6)&&transform[3]===0&&transform[7]===0&&transform[11]===0&&transform[15]===1,'node transform 必须是有限仿射矩阵');
  const determinant=transform[0]*(transform[5]*transform[10]-transform[9]*transform[6])-transform[4]*(transform[1]*transform[10]-transform[9]*transform[2])+transform[8]*(transform[1]*transform[6]-transform[5]*transform[2]);
  check(Math.abs(determinant)>1e-12,'node transform 不可奇异');
  check(indices.length<=MAX_VERTICES*3,'索引数量超限');
  return {positions,normals:normals??generatedNormals(positions,indices),uvs:uvs??positions.map(()=>[0,0]),indices,material,transform};
}
const defaultMaterial = name => ({name,base_color:[1,1,1,1],metallic:0,roughness:1,emissive:[0,0,0],base_color_texture:null,metallic_roughness_texture:null,emissive_texture:null,alpha_mode:'OPAQUE',alpha_cutoff:0.5,double_sided:false});
function imageMime(bytes,hint) {
  if([137,80,78,71,13,10,26,10].every((v,i)=>bytes[i]===v)) return 'image/png';
  if(bytes[0]===255&&bytes[1]===216&&bytes[2]===255) return 'image/jpeg';
  fail(`仅支持 PNG/JPEG 贴图 (${hint})`);
}
function dataUri(uri) {
  const match=/^data:([^;,]*);base64,([a-z0-9+/=\r\n]*)$/i.exec(uri);
  check(match,'只支持 base64 data URI');
  let bytes; try {bytes=Uint8Array.from(atob(match[2]),c=>c.charCodeAt(0));} catch {fail('base64 无效');}
  check(bytes.length<=MAX_BYTES,'data URI 过大');return bytes;
}
/** Files may be browser File[] or a Map<string, Uint8Array>. Never fetches URLs. */
export async function parseModelFiles(files, entryName) {
  const resources=new Map(); let total=0;
  for(const [name,value] of files instanceof Map ? files : Array.from(files,f=>[f.webkitRelativePath||f.name,f])) {
    const key=pathKey(name); check(key&&!resources.has(key),'重复文件路径');
    const bytes=value instanceof Uint8Array?value:new Uint8Array(await value.arrayBuffer());
    total+=bytes.length;check(total<=MAX_BYTES,'输入资源总量超过 64 MiB');resources.set(key,bytes);
  }
  const entries=Array.from(resources.keys()).filter(name=>/\.(obj|gltf|glb|glf)$/i.test(name));
  const entry=entryName?pathKey(entryName):(entries.length===1?entries[0]:null);
  check(entry&&resources.has(entry),'请选择唯一模型主文件（配套 MTL/贴图/buffer 可同时选择）');
  const bytes=resources.get(entry);
  const read=name=>{check(resources.has(name),`缺少配套文件 ${name}`);return resources.get(name);};
  let result;
  const binaryGltf=bytes.length>=4&&new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength).getUint32(0,true)===0x46546c67;
  if(binaryGltf) result=parseGltf(bytes,entry,read);
  else if(/\.obj$/i.test(entry)) result=parseObj(new TextDecoder().decode(bytes),entry,read);
  else {check(/\.gltf$/i.test(entry),'GLB/glf 魔数无效');result=parseGltf(bytes,entry,read);}
  if(result.primitives.some(p=>p.material==null)) {
    const material=defaultMaterial('Default');material.metallic=!binaryGltf&&/\.obj$/i.test(entry)?0:1;
    const index=result.materials.length;result.materials.push(material);
    for(const p of result.primitives)if(p.material==null)p.material=index;
  }
  check(result.primitives.length>0&&result.primitives.length<=4096,'primitive 数量为空或超过 4096');
  check(result.primitives.reduce((n,p)=>n+p.positions.length,0)<=MAX_VERTICES,'总顶点数量超过 1,000,000');
  check(result.materials.length<=4096&&result.images.length<=1024,'材质/贴图数量超限');
  check(result.materials.every(m=>m.base_color.every(n=>Number.isFinite(n)&&n>=0&&n<=1)&&m.emissive.every(n=>Number.isFinite(n)&&n>=0&&n<=1)),'材质颜色参数必须在 0..1');
  // Content identity includes geometry, all material semantics and original encoded images.
  const body=new TextEncoder().encode(JSON.stringify(result));
  check(globalThis.crypto?.subtle,'当前环境缺少 SHA-256 安全摘要 API');
  const hash=new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256',body));
  return {version:1,id:`model-${Array.from(hash,b=>b.toString(16).padStart(2,'0')).join('')}`,name:entry.split('/').pop(),...result};
}
// glTF ignores image color profiles. Strip profile chunks only from the preview copy.
function previewBytes(image) {
  const data=new Uint8Array(image.bytes),parts=[];
  if(image.mime_type==='image/png') {
    check(data.length>=33,'PNG header 截断');const v=new DataView(data.buffer);
    check(data[24]===8,'当前只支持 8-bit PNG 预览（原始bytes保留）');parts.push(data.subarray(0,8));
    let offset=8;
    while(offset<data.length){check(offset+12<=data.length,'PNG chunk 截断');const length=v.getUint32(offset),end=offset+12+length;check(end<=data.length,'PNG chunk 越界');const type=String.fromCharCode(...data.subarray(offset+4,offset+8));if(!['iCCP','gAMA','cHRM','sRGB'].includes(type))parts.push(data.subarray(offset,end));offset=end;}
  } else {
    check(data[0]===255&&data[1]===216,'JPEG header 无效');parts.push(data.subarray(0,2));let offset=2;
    while(offset<data.length){check(data[offset]===255,'JPEG marker 无效');const start=offset;while(data[offset]===255)offset++;const marker=data[offset++];if(marker===0xda||marker===0xd9){parts.push(data.subarray(start));break;}check(offset+2<=data.length,'JPEG marker 截断');const length=(data[offset]<<8)|data[offset+1];check(length>=2&&offset+length<=data.length,'JPEG marker 越界');if(!(marker===0xe2&&String.fromCharCode(...data.subarray(offset+2,offset+14))==='ICC_PROFILE\0'))parts.push(data.subarray(start,offset+length));offset+=length;}
  }
  return parts;
}
/** Decode preview pixels without changing encoded originals or the stable content ID. */
export async function decodeImportedImages(model) {
  check(typeof createImageBitmap==='function','当前浏览器不支持图片解码');
  let total=0;
  for(const image of model.images) {
    const bitmap=await createImageBitmap(new Blob(previewBytes(image),{type:image.mime_type}),{premultiplyAlpha:'none',colorSpaceConversion:'none',imageOrientation:'none'});
    try {
      check(bitmap.width>0&&bitmap.height>0&&bitmap.width<=8192&&bitmap.height<=8192,'贴图尺寸超限 (8192)');
      total+=bitmap.width*bitmap.height*4;check(total<=MAX_BYTES,'解码后贴图总量超过 64 MiB');
      const canvas=typeof OffscreenCanvas==='function'?new OffscreenCanvas(bitmap.width,bitmap.height):Object.assign(document.createElement('canvas'),{width:bitmap.width,height:bitmap.height});
      // Read an unshaded RGBA8 attachment: no canvas2d premultiplication or color conversion.
      const gl=canvas.getContext('webgl2',{premultipliedAlpha:false});check(gl,'无法创建 WebGL2 图片解码画布');
      const texture=gl.createTexture(),framebuffer=gl.createFramebuffer();check(texture&&framebuffer,'图片解码资源分配失败');
      try {
        gl.bindTexture(gl.TEXTURE_2D,texture);gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL,gl.NONE);
        gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL,false);gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL,false);
        gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA8,gl.RGBA,gl.UNSIGNED_BYTE,bitmap);
        gl.bindFramebuffer(gl.FRAMEBUFFER,framebuffer);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);
        check(gl.checkFramebufferStatus(gl.FRAMEBUFFER)===gl.FRAMEBUFFER_COMPLETE,'图片解码 framebuffer 不完整');
        const rgba=new Uint8Array(bitmap.width*bitmap.height*4);gl.readPixels(0,0,bitmap.width,bitmap.height,gl.RGBA,gl.UNSIGNED_BYTE,rgba);
        check(gl.getError()===gl.NO_ERROR,'图片解码 GPU 读取失败');image.width=bitmap.width;image.height=bitmap.height;image.rgba8=Array.from(rgba);
      } finally {gl.deleteFramebuffer(framebuffer);gl.deleteTexture(texture);gl.getExtension('WEBGL_lose_context')?.loseContext();}
    } finally { bitmap.close(); }
  }
  return model;
}
function parseObj(text,entry,read) {
  const v=[],vt=[],vn=[],groups=[],materials=[],images=[];let current='',smoothing=false;
  const materialIds=new Map(),imageIds=new Map();
  function image(name,base) {const path=relative(base,name);if(imageIds.has(path))return imageIds.get(path);const bytes=read(path);const id=images.length;images.push({name:path,mime_type:imageMime(bytes,path),bytes:Array.from(bytes)});imageIds.set(path,id);return id;}
  function mtl(source,path) {
    let material;
    for(const raw of source.split(/\r?\n/)) {
      const line=raw.replace(/\s*#.*$/,'').trim();if(!line)continue;
      const [op,...args]=line.split(/\s+/), numbers=()=>args.map(Number);
      if(op==='newmtl'){const name=args.join(' ');check(name&&!materialIds.has(name),'MTL 材质名称为空或重复');material=defaultMaterial(name);materialIds.set(name,materials.length);materials.push(material);continue;}
      check(material,`MTL ${op} 出现在 newmtl 前`);
      if(op==='Kd') material.base_color.splice(0,3,...finite(numbers(),3,'Kd'));
      else if(op==='Ke') material.emissive=finite(numbers(),3,'Ke');
      else if(op==='Pr'||op==='Pm'){const values=numbers();check(values.length===1&&values[0]>=0&&values[0]<=1,`MTL ${op} 无效`);material[op==='Pr'?'roughness':'metallic']=values[0];}
      else if(op==='d'||op==='Tr'){check(args.length===1&&Number(args[0])=== (op==='d'?1:0),'暂不支持 OBJ 透明材质');}
      else if(op==='map_Kd'||op==='map_Ke'){check(!args[0]?.startsWith('-'),'暂不支持 MTL 贴图选项');material[op==='map_Kd'?'base_color_texture':'emissive_texture']=image(args.join(' '),path);}
      else if(op==='Ka'||op==='Ks'){check(numbers().every(n=>n===0),'不支持非零 MTL Ka/Ks，请转换为 PBR');}
      else if(op==='Ns'){const n=Number(args[0]);check(Number.isFinite(n)&&n>=0,'Ns 无效');material.roughness=Math.sqrt(2/(n+2));}
      else if(op==='illum'){check(['0','1','2'].includes(args[0]),'不支持此 MTL illum');}
      else fail(`不支持 MTL 指令 ${op}`);
    }
  }
  for(const raw of text.split(/\r?\n/)) {
    const line=raw.replace(/\s*#.*$/,'').trim();if(!line)continue;
    const [op,...args]=line.split(/\s+/);
    if(op==='v') {check(args.length===3,'仅支持 XYZ OBJ 顶点（不接受颜色/W）');v.push(finite(args.map(Number),3,'v'));}
    else if(op==='vt'){check(args.length===2,'仅支持二维 OBJ UV');vt.push(finite(args.map(Number),2,'vt'));}
    else if(op==='vn')vn.push(finite(args.map(Number),3,'vn'));
    else if(op==='mtllib'){check(args.length===1,'每条 mtllib 需一个文件名');const path=relative(entry,args[0]);mtl(new TextDecoder().decode(read(path)),path);}
    else if(op==='usemtl'){current=args.join(' ');check(current,'usemtl 为空');}
    else if(op==='f') {
      check(args.length===3,'只接受 OBJ 三角形面，请先三角化以避免凹多边形失真');
      let group=groups.at(-1);if(!group||group.name!==current){group={name:current,corners:[]};groups.push(group);}
      for(const corner of args){const parts=corner.split('/');check(parts.length<=3&&parts[0],'OBJ 面索引无效');group.corners.push(parts.map((s,i)=>{if(!s)return null;const n=Number(s),length=[v,vt,vn][i].length,index=n<0?length+n:n-1;check(Number.isInteger(n)&&n!==0&&index>=0&&index<length,'OBJ 索引越界');return index;}));}
    } else if(op==='s') {check(args.length===1,'OBJ smoothing group 无效');smoothing ||= !['off','0'].includes(args[0]);}
    else if(!['o','g'].includes(op))fail(`不支持 OBJ 指令 ${op}`);
    check(v.length<=MAX_VERTICES,'OBJ 顶点数过大');
  }
  const primitives=groups.map(g=>{
    check(!g.name||materialIds.has(g.name),`找不到 OBJ 材质 ${g.name}`);
    const hasUv=g.corners.some(c=>c[1]!=null),hasNormal=g.corners.some(c=>c[2]!=null);
    check(!hasUv||g.corners.every(c=>c[1]!=null),'面混合缺失 UV');check(!hasNormal||g.corners.every(c=>c[2]!=null),'面混合缺失法线');
    check(!smoothing||hasNormal,'启用 smoothing group 的 OBJ 必须导出显式法线');
    const material=g.name?materialIds.get(g.name):null;
    if(material!=null&&[materials[material].base_color_texture,materials[material].emissive_texture].some(x=>x!=null))check(hasUv,'贴图材质缺少 UV');
    // OBJ convention uses bottom-left UV origin; glTF/image descriptors use top-left.
    return primitive(g.corners.map(c=>v[c[0]]),hasNormal?g.corners.map(c=>vn[c[2]]):null,hasUv?g.corners.map(c=>[vt[c[1]][0],1-vt[c[1]][1]]):null,g.corners.map((_,i)=>i),material);
  });
  return {primitives,materials,images};
}
function parseGltf(bytes,entry,read) {
  let json,bin;
  const view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  if(bytes.length>=4&&view.getUint32(0,true)===0x46546c67) {
    check(bytes.length>=20&&view.getUint32(4,true)===2&&view.getUint32(8,true)===bytes.length,'GLB 版本/长度无效');
    let offset=12,chunk=0;
    while(offset<bytes.length){check(offset+8<=bytes.length,'GLB chunk 截断');const length=view.getUint32(offset,true),type=view.getUint32(offset+4,true);offset+=8;check(length%4===0&&offset+length<=bytes.length,'GLB chunk 越界');const data=bytes.slice(offset,offset+length);offset+=length;
      if(chunk===0){check(type===0x4e4f534a,'GLB 首 chunk 必须 JSON');json=new TextDecoder().decode(data);}else if(type===0x004e4942&&!bin)bin=data;else fail('不支持 GLB 额外/重复 chunk');chunk++;}
  } else json=new TextDecoder().decode(bytes);
  let doc;try{doc=JSON.parse(json);}catch{fail('glTF JSON 无效');}
  check(doc.asset?.version==='2.0'&&!doc.asset.minVersion,'仅支持 glTF 2.0');
  check(!(doc.extensionsRequired?.length)&&!(doc.extensionsUsed?.length),'暂不支持 glTF 扩展（含 Draco/meshopt/texture_transform）');
  check(!(doc.animations?.length)&&!(doc.skins?.length),'暂不支持骨骼/动画 glTF');
  check(!(doc.cameras?.length),'暂不支持 glTF 相机');
  const buffers=(doc.buffers??[]).map((b,i)=>{const data=b.uri?(b.uri.startsWith('data:')?dataUri(b.uri):read(relative(entry,b.uri))):(i===0?bin:null);check(data&&Number.isSafeInteger(b.byteLength)&&b.byteLength>0&&b.byteLength<=data.length&&data.length-b.byteLength<=3,'buffer 长度无效');return data;});
  function bufferView(index) {const b=doc.bufferViews?.[index];check(b&&buffers[b.buffer]&&!b.extensions,'bufferView 无效');const offset=b.byteOffset??0;check(Number.isSafeInteger(offset)&&offset>=0&&Number.isSafeInteger(b.byteLength)&&b.byteLength>=0&&offset+b.byteLength<=buffers[b.buffer].length,'bufferView 越界');return {bytes:buffers[b.buffer].subarray(offset,offset+b.byteLength),stride:b.byteStride};}
  function accessor(index,expected) {
    const a=doc.accessors?.[index];check(a&&!a.sparse&&!a.extensions&&a.type===expected&&Number.isSafeInteger(a.count)&&a.count>0&&a.count<=MAX_VERTICES*3,'accessor 类型/数量无效或 sparse 不支持');
    const size={5120:1,5121:1,5122:2,5123:2,5125:4,5126:4}[a.componentType],components={SCALAR:1,VEC2:2,VEC3:3,VEC4:4}[a.type];check(size&&components,'accessor componentType 无效');
    const b=bufferView(a.bufferView),offset=a.byteOffset??0,stride=b.stride??size*components;
    check(Number.isSafeInteger(offset)&&offset>=0&&Number.isSafeInteger(stride)&&stride>=size*components&&stride%size===0&&offset%size===0&&offset+(a.count-1)*stride+size*components<=b.bytes.length,'accessor 越界/stride 无效');
    const data=new DataView(b.bytes.buffer,b.bytes.byteOffset,b.bytes.byteLength),readers={5120:'getInt8',5121:'getUint8',5122:'getInt16',5123:'getUint16',5125:'getUint32',5126:'getFloat32'};
    check(!a.normalized||![5125,5126].includes(a.componentType),'normalized componentType 无效');
    return Array.from({length:a.count},(_,i)=>Array.from({length:components},(_,k)=>{let n=data[readers[a.componentType]](offset+i*stride+k*size,true);if(a.normalized)n=a.componentType===5120?Math.max(n/127,-1):a.componentType===5122?Math.max(n/32767,-1):n/(a.componentType===5121?255:65535);check(Number.isFinite(n),'accessor 含非有限值');return n;}));
  }
  const images=(doc.images??[]).map(image=>{check(!image.extensions,'图片扩展不支持');check((image.uri!=null)!==(image.bufferView!=null),'image 必须有一个数据源');const data=image.uri?(image.uri.startsWith('data:')?dataUri(image.uri):read(relative(entry,image.uri))):bufferView(image.bufferView).bytes;const mime=imageMime(data,image.name??image.uri);check(!image.mimeType||image.mimeType===mime,'图片 MIME 与魔数不符');return {name:image.name??image.uri??'embedded',mime_type:mime,bytes:Array.from(data)};});
  function texture(info) {if(info==null)return null;check(!info.extensions&&(info.texCoord??0)===0,'只支持 TEXCOORD_0 且不支持纹理变换');const t=doc.textures?.[info.index];check(t&&!t.extensions&&images[t.source],'texture source 无效');if(t.sampler!=null){const s=doc.samplers?.[t.sampler];check(s&&!s.extensions&&(s.wrapS??10497)===10497&&(s.wrapT??10497)===10497&&[undefined,9987].includes(s.minFilter)&&[undefined,9729].includes(s.magFilter),'仅支持 repeat/linear 采样器');}return t.source;}
  const materials=(doc.materials??[]).map((m,i)=>{check(!m.extensions&&!m.normalTexture&&!m.occlusionTexture,'暂不支持材质扩展/normal/occlusion 贴图');const p=m.pbrMetallicRoughness??{};const result={...defaultMaterial(m.name??`Material ${i+1}`),base_color:finite(p.baseColorFactor??[1,1,1,1],4,'baseColorFactor'),metallic:p.metallicFactor??1,roughness:p.roughnessFactor??1,emissive:finite(m.emissiveFactor??[0,0,0],3,'emissiveFactor'),base_color_texture:texture(p.baseColorTexture),metallic_roughness_texture:texture(p.metallicRoughnessTexture),emissive_texture:texture(m.emissiveTexture),alpha_mode:m.alphaMode??'OPAQUE',alpha_cutoff:m.alphaCutoff??0.5,double_sided:m.doubleSided??false};check(result.base_color.every(n=>n>=0&&n<=1)&&result.emissive.every(n=>n>=0&&n<=1)&&result.metallic>=0&&result.metallic<=1&&result.roughness>=0&&result.roughness<=1&&result.alpha_mode==='OPAQUE','暂只支持不透明 PBR 材质（参数须在 0..1）');return result;});
  const primitives=[];const visited=new Set(),active=new Set();
  function visit(index,parent) {check(Number.isInteger(index)&&doc.nodes?.[index]&&!active.has(index)&&!visited.has(index),'node 索引无效/循环/多父节点');active.add(index);visited.add(index);const node=doc.nodes[index];check(node.skin==null&&!node.weights&&!node.extensions,'不支持 skin/morph/节点扩展');const transform=multiply(parent,matrix(node));
    if(node.mesh!=null){const mesh=doc.meshes?.[node.mesh];check(mesh?.primitives?.length&&!mesh.weights&&!mesh.extensions,'mesh 无效');for(const p of mesh.primitives){check((p.mode??4)===4&&!p.targets&&!p.extensions,'只支持 TRIANGLES，不支持 morph/压缩');check(p.attributes&&Object.keys(p.attributes).every(k=>['POSITION','NORMAL','TEXCOORD_0'].includes(k)),'不支持 vertex color/tangent/额外 UV/skin attributes');check(doc.accessors?.[p.attributes.POSITION]?.componentType===5126,'POSITION 必须 FLOAT');const positions=accessor(p.attributes.POSITION,'VEC3');const normals=p.attributes.NORMAL==null?null:accessor(p.attributes.NORMAL,'VEC3'),uvs=p.attributes.TEXCOORD_0==null?null:accessor(p.attributes.TEXCOORD_0,'VEC2');if(p.indices!=null)check([5121,5123,5125].includes(doc.accessors?.[p.indices]?.componentType)&&!doc.accessors[p.indices].normalized,'索引必须 unsigned integer');const indices=p.indices==null?positions.map((_,i)=>i):accessor(p.indices,'SCALAR').flat();check(p.material==null||materials[p.material],'material 索引无效');if(p.material!=null&&[materials[p.material].base_color_texture,materials[p.material].metallic_roughness_texture,materials[p.material].emissive_texture].some(x=>x!=null))check(uvs,'贴图 primitive 缺少 TEXCOORD_0');primitives.push(primitive(positions,normals,uvs,indices,p.material??null,transform));}}
    for(const child of node.children??[])visit(child,transform);active.delete(index);
  }
  check(doc.scenes?.length,'glTF 必须定义 scene');const scene=doc.scenes[doc.scene??0];check(scene&&!scene.extensions,'scene 无效');for(const node of scene.nodes??[])visit(node,identity());
  return {primitives,materials,images};
}
