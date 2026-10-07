// Read-only setup/removal fixtures. No real installation, registry or deletion.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { resolve, extname, sep } from 'node:path';
const types = {'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.png':'image/png','.ttf':'font/ttf'};
const fixture = `<script>
window.__TAURI__={event:{listen:async()=>()=>{}},core:{invoke:async(name,args)=>{
if(name==='get_default_install_dir')return 'C:\\\\Users\\\\Player\\\\AppData\\\\Local\\\\Programs\\\\ChillLauncher';
if(name==='removal_plan')return ['C:\\\\Games\\\\ChillLauncher','C:\\\\Users\\\\Player\\\\AppData\\\\Roaming\\\\.minecraft','D:\\\\Minecraft'];
if(name==='install_launcher'||name==='uninstall'){await new Promise(r=>setTimeout(r,1000));return 'fixture';}
if(name==='win_close'||name==='win_minimize'||name==='win_maximize'||name==='launch_app_and_exit')return null;
if(name==='pick_game_folder'||name==='select_install_folder')return null;
throw Error('Fixture does not perform '+name);
}}};
addEventListener('DOMContentLoaded',()=>{const screen=new URL(location.href).searchParams.get('screen');
if(screen){for(const el of document.querySelectorAll('.installer-screen'))el.classList.toggle('active',el.id===screen);
for(const id of ['confirm','working','complete','error']){const el=document.getElementById(id);if(el)el.classList.toggle('hidden',id!==screen);}}
});
</script>`;
createServer(async(req,res)=>{
const url=new URL(req.url,'http://localhost'), uninstall=url.pathname.startsWith('/removal/');
const root=resolve(uninstall?'uninstaller/ui':'installer/src');
let path=resolve(root,'.'+decodeURIComponent(url.pathname.replace(/^\/(setup|removal)/,'') || '/index.html'));
if(!path.startsWith(root+sep)){res.writeHead(403).end();return;}
try { let data=await readFile(path);
if(extname(path)==='.html')data=Buffer.from(data.toString().replace('<script type="module"',fixture+'<script type="module"'));
res.writeHead(200,{'Content-Type':types[extname(path)]||'application/octet-stream','Cache-Control':'no-store'}).end(data);
}catch{res.writeHead(404).end();}
}).listen(4178,'127.0.0.1',()=>console.log('Setup/removal fixture: http://127.0.0.1:4178/setup/index.html'));
