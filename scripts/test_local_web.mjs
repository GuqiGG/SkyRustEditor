// Serve the current build while reusing the desktop's read-only asset service.
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {resolve, sep} from 'node:path';
export async function localWeb(upstream) {
 const root=resolve(process.env.SKY_TEST_WEB_ROOT??'web');
 const server=createServer(async(req,res)=>{
  try {
   const url=new URL(req.url,'http://localhost');
   if(url.pathname.startsWith('/__')) {
    const reply=await fetch(upstream+url.pathname+url.search);
    res.writeHead(reply.status,Object.fromEntries([...reply.headers].filter(([k])=>!['transfer-encoding','content-encoding','content-length'].includes(k))));
    res.end(Buffer.from(await reply.arrayBuffer()));return;
   }
   const path=resolve(root,'.'+decodeURIComponent(url.pathname==='/'?'/index.html':url.pathname));
   if(!path.startsWith(root+sep)){res.writeHead(403);res.end();return;}
   const body=await readFile(path);
   const type=path.endsWith('.wasm')?'application/wasm':/\.m?js$/.test(path)?'text/javascript':path.endsWith('.css')?'text/css':path.endsWith('.html')?'text/html':'application/octet-stream';
   res.writeHead(200,{'Content-Type':type,'Cache-Control':'no-store','Cross-Origin-Opener-Policy':'same-origin','Cross-Origin-Embedder-Policy':'require-corp'});res.end(body);
  } catch {res.writeHead(404);res.end();}
 });
 await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
 return {origin:'http://127.0.0.1:'+server.address().port,close:()=>new Promise(resolve=>server.close(resolve))};
}
