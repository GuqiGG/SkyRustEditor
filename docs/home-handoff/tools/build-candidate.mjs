import assert from 'node:assert/strict';
import fs from 'node:fs';
import {createHash} from 'node:crypto';
import {fileURLToPath} from 'node:url';

const out = (name) => fileURLToPath(new URL(name, import.meta.url));
const assets = process.argv[2];
assert(assets, 'Pass the local game assets root (read only)');
const sha = b => createHash('sha256').update(b).digest('hex');
const u32 = v => { const b = Buffer.alloc(4); b.writeUInt32LE(v); return b; };
const nullRef = 0xffffffff;
function readTGCL(buffer) {
  const word = p => buffer.readUInt32LE(p);
  assert.equal(buffer.toString('ascii',0,4), 'TGCL');
  assert.equal(word(4), 1);
  const [nt,nf,no,nr,to,fo,so,doo,size] = Array.from({length:9},(_,i)=>word(8+i*4));
  assert.equal(size, buffer.length);
  const endString = start => { const end = buffer.indexOf(0,start); assert(end>=start); return end; };
  const pool = start => { const end = endString(so+start); assert(end < doo); return buffer.toString('utf8',so+start,end); };
  const fields = Array.from({length:nf},(_,i)=>{
    const p = fo+i*16;
    return {kind:word(p),name:pool(word(p+4)),size:word(p+8),extra:word(p+12)};
  });
  const types = Array.from({length:nt},(_,i)=>{
    const p = to+i*12;
    return {name:pool(word(p)),fields:fields.slice(word(p+4),word(p+4)+word(p+8))};
  });
  let p = doo;
  let refs = 0, nonNullRefs = 0;
  const nextWord = () => { const value = word(p); p+=4; return value; };
  const readRef = () => { const r = nextWord(); refs++; if(r!==nullRef) { nonNullRefs++; assert(r<no); } return r; };
  const readFields = (type, depth) => {
    assert(depth<=8);
    return Object.fromEntries(types[type].fields.map(f=>{
      const start = p;
      switch(f.kind) {
        case 0: p+=f.size; break;
        case 1: p=endString(p)+1; break;
        case 2: readRef(); break;
        case 3: {
          const count=nextWord();
          for(let i=0;i<count;i++) f.extra===nullRef ? readRef() : readFields(f.extra, depth+1);
          break;
        }
        default: throw Error('Unknown TGCL field kind');
      }
      assert(p<=buffer.length);
      return [f.name,buffer.subarray(start,p)];
    }));
  };
  const objects = Array.from({length:no},()=>{
    const start=p, type=nextWord(), end=endString(p), name=buffer.toString('utf8',p,end);
    p=end+1;
    const vals=readFields(type,0);
    return {type,name,vals,record:buffer.subarray(start,p)};
  });
  assert.equal(p,buffer.length);
  return {types,objects,dataOffset:doo,refs,nonNullRefs,headerRefs:nr};
}

const original=fs.readFileSync(out('original.Objects.level.bin'));
const originalTgcl=readTGCL(original);
assert(original.equals(fs.readFileSync(out('edited_Objects.level.bin'))));
const zip=readTGCL(fs.readFileSync(out('zip-reference/Objects.level.bin')));
const sample=readTGCL(fs.readFileSync(assets+'/dawn/Data/Levels/MainStreet_ShopProps/Objects.level.bin'));
const {types,objects}=originalTgcl;
const levelMesh=types.findIndex(t=>t.name==='LevelMesh');
const stool=sample.objects[144];
assert.equal(sample.types[stool.type].name,'LevelMesh');
const cstr = s => Buffer.from(s+'\0','utf8');
assert(stool.vals.resourceName.equals(cstr('P_AP22StepStool')));
const counts=t=>[t.objects.length,t.headerRefs,t.refs,t.nonNullRefs];
console.log({original:counts(originalTgcl),zip:counts(zip),sample:counts(sample)});
assert.equal(originalTgcl.refs,originalTgcl.headerRefs);
assert.equal(zip.refs,zip.headerRefs);
assert.equal(sample.refs,sample.headerRefs);
console.log('home mesh count:',objects.filter(o=>o.type===levelMesh).length);
const homeMeshes=objects.filter(o=>o.type===levelMesh);
const declaration=(t, ts)=>t.fields.map(f=>[f.name,f.kind,f.size,f.kind===3 && f.extra!==nullRef?declaration(ts[f.extra],ts):f.extra]);
const shopSchema=declaration(sample.types[stool.type],sample.types);
const homeSchema=declaration(types[levelMesh],types);
const homeOnly=['computeAdjacency','reflected'];
assert.deepEqual(homeSchema.filter(([name])=>!homeOnly.includes(name)),shopSchema);
const defaults=homeMeshes.find(o=>o.vals.enabled[0]&&o.vals.render[0]&&!o.vals.animated[0]&&!o.vals.baked[0]);
assert(defaults);
console.log('home template flags:', defaults.name, defaults.vals.resourceName.toString(), homeOnly.map(name=>[name,defaults.vals[name][0]]));
const archiveJson=JSON.parse(fs.readFileSync(out('zip-reference/Objects.level.json'),'utf8'));
assert.equal(Number(archiveJson.MemorySize),255360);
assert.equal(Object.keys(archiveJson.classes).length,zip.types.length);
const comparable = zip.objects.filter(o=>o.name && archiveJson[o.name]);
assert(comparable.length > 1000);
for (const o of comparable) assert(Object.hasOwn(archiveJson[o.name],zip.types[o.type].name));
console.log('archive JSON matching named objects:',comparable.length);

const scene=JSON.parse(fs.readFileSync(out('../home-user.scene.json'),'utf8'));
assert.equal(scene.level,'initial/data/levels/candlespace');
const placements=scene.nodes.filter(o=>o.kind==='asset');
assert.deepEqual(placements.map(o=>o.id),[178,179,180,181,182]);
const resources=new Map([
  ['CharSkyKid_Prop_MischiefChair_CompOcc_ZipPos_ZipUvs_StripUv13_StripNorm','CharSkyKid_Prop_MischiefChair'],
  ['P_AP22StepStool_CompOcc','P_AP22StepStool'],
]);
const meshDir=assets+'/initial/Data/Meshes/Bin/';
const defs=fs.readFileSync(assets+'/initial/Data/Resources/MeshDefs.lua','utf8');
const flags=Object.fromEntries(['baked','collision','occludeCamera','jumpable','jumpAuto','playSoundIfRepulsion'].map(k=>[k,Buffer.from([0])]));
const guidSet=new Set(objects.map(o=>o.vals.bstGuid?.readUInt32LE(0)));
const nameSet=new Set(objects.map(o=>o.name));
const mapping=[];
const records=placements.map((node,i)=>{
  const stem=[...resources.keys()].find(stem=>node.asset_key==='initial/data/meshes/bin/'+stem.toLowerCase()+'.mesh');
  assert(stem);
  const resource=resources.get(stem);
  assert(defs.includes('resource "Mesh" "'+resource+'"'));
  assert(fs.statSync(meshDir+stem+'.mesh').size>0);
  // shortcut: the five input nodes have identity rotation/scale, so reject other transforms.
  assert.deepEqual(node.rotation??[0,0,0],[0,0,0]);
  assert.deepEqual(node.scale??[1,1,1],[1,1,1]);
  assert(node.position.length===3 && node.position.every(Number.isFinite));
  const basis=[1,0,0,0,0,1,0,0,0,0,1,0,...node.position,1];
  const transform=Buffer.alloc(64);
  basis.forEach((v,j)=>transform.writeFloatLE(v,j*4));
  const guid=4000000000+node.id;
  assert(!guidSet.has(guid)); guidSet.add(guid);
  const name='BstNode_'+guid;
  assert(!nameSet.has(name)); nameSet.add(name);
  const overrides={...flags,transform,bstGuid:u32(guid),resourceName:cstr(resource)};
  if (node.id===178) {
    // This exact chair has no shipped LevelMesh template. Use a neutral MeshSh approximation.
    const tex=(uniform)=>Buffer.concat([u32(2),Buffer.alloc(16),cstr(uniform),cstr('White')]);
    overrides.shaderParams=Buffer.concat([u32(2),tex('u_lightTex'),tex('u_diffuse1Tex')]);
  }
  const values=types[levelMesh].fields.map(f=>overrides[f.name]??stool.vals[f.name]??defaults.vals[f.name]);
  mapping.push({id:node.id,index:objects.length+i,name,resource,position:node.position});
  return Buffer.concat([u32(levelMesh),cstr(name),...values]);
});
const candidate=Buffer.concat([original,...records]);
candidate.writeUInt32LE(objects.length+records.length,16);
candidate.writeUInt32LE(candidate.length,40);
const checked=readTGCL(candidate);
assert.equal(checked.objects.length,10099);
assert.equal(checked.refs,originalTgcl.refs);
assert.equal(checked.nonNullRefs,originalTgcl.nonNullRefs);
for(const [start,end] of [[0,16],[20,40],[44,original.length]]) {
  assert(candidate.subarray(start,end).equals(original.subarray(start,end)));
}
for(const row of mapping) {
  const o=checked.objects[row.index];
  assert.equal(o.type,levelMesh);
  assert.equal(o.name,row.name);
  assert(o.vals.resourceName.equals(cstr(row.resource)));
  assert.equal(o.vals.render[0],1);
  assert.equal(o.vals.enabled[0],1);
  assert.equal(o.vals.baked[0],0);
  assert.deepEqual(row.position.map(Math.fround),[48,52,56].map(p=>o.vals.transform.readFloatLE(p)));
}
fs.writeFileSync(out('candidate.Objects.level.bin'),candidate);
const report={originalSha256:sha(original),candidateSha256:sha(candidate),candidateBytes:candidate.length,originalObjects:objects.length,candidateObjects:checked.objects.length,references:checked.refs,mapping};
fs.writeFileSync(out('mapping.json'),JSON.stringify(report,null,2)+'\n');
console.log(report);
