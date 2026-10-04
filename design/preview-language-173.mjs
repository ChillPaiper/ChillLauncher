// Full UI with read-only fixture IPC; no game, network adapter or auth operations.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, resolve, sep } from 'node:path';
const src = resolve('src'), themes = resolve('download-site-beta/themes/v2');
const ids = ['autumn', 'halloween', 'winter', 'new-year', 'spring', 'summer'];
const types = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png', '.ttf': 'font/ttf', '.json': 'application/json' };
const fixture = `<script>
const fixtureListeners=new Map();
let fixtureManifestMode='network';
window.__TAURI__={event:{listen:async(name,cb)=>{const list=fixtureListeners.get(name)||[];list.push(cb);fixtureListeners.set(name,list);return()=>{};}},core:{invoke:async(name,{id}={})=>{
if(name==='list_theme_cache')return ['autumn','halloween','winter','new-year','spring','summer'];
if(name==='read_theme')return (await fetch('/__themes/'+id+'.json')).json();
if(name==='read_theme_art'){const blob=await(await fetch('/__themes/'+id+'.png')).blob();return new Promise((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>resolve(reader.result);reader.onerror=reject;reader.readAsDataURL(blob)})}
if(name==='refresh_theme')return false;
if(name==='set_download_source')return null;
if(name==='get_game_dir')return 'C:\\\\Preview\\\\.minecraft';
if(name==='check_folder_exists')return true;
if(name==='get_system_ram_mb')return 16384;
if(name==='get_running_game_count')return 0;
if(name==='get_installed_versions')return {'1.21.1':{installed:true,vanilla:true,forge:true}};
if(name==='get_installed_version_sizes')return {'1.21.1':135000000};
if(name==='fetch_version_manifest'){if(fixtureManifestMode==='failed')throw Error('Fixture: regional block');if(fixtureManifestMode==='bundled')return {...await(await fetch('/__manifest')).json(),_catalog_source:'bundled'};return {versions:[{id:'1.21.1',type:'release',url:'https://example.invalid/1.21.1.json'},{id:'1.7.10',type:'release',url:'https://example.invalid/1.7.10.json'}]};}
if(name==='fetch_loader_availability')return {minecraft:'1.21.1',loaders:{forge:{version:'52.1.14'}}};
if(name==='list_accounts'||name==='list_mods')return [];
if(name==='get_account_skin')return null;
if(name==='server_versions')return ['1.21.1','1.20.6'];
if(name==='server_status')return {installed:true,running:false,eulaAccepted:false};
if(name==='vpn_room_status')return {state:'idle'};
throw Error('UI preview does not perform '+name);
}}};</script>`;
const controls = `<script type="module">
import{toast}from'/js/toast.js';import{showConfirm}from'/js/confirm.js';
import{initVersions}from'/js/versions.js';
const controls=document.createElement('div');controls.style='position:fixed;right:12px;top:50px;z-index:9999;display:flex;gap:6px';
for(const [label,action]of[
['Preview: room',()=>{for(const cb of fixtureListeners.get('vpn-room-status')||[])cb({payload:{state:'connected',mode:'guest',code:'ABCDEF',participants:3,localAddress:'10.10.0.1:1488',transport:'relay',members:[{slot:1,host:true,connected:true,profile:{nickname:'HostPlayer',provider:'microsoft'}},{slot:2,self:true,connected:true,profile:{nickname:'ElyPlayer',provider:'elyby'}},{slot:3,connected:false,profile:{nickname:'OfflinePlayer',provider:'offline'}}]}});document.getElementById('btn-rooms').click()}],
['Preview: host',()=>{for(const cb of fixtureListeners.get('vpn-room-status')||[])cb({payload:{state:'connected',mode:'host',code:'ABCDEF',participants:14,transport:'relay',members:Array.from({length:14},(_,i)=>({slot:i+1,host:i===0,self:i===0,connected:true,profile:{nickname:'Player_'+(i+1),provider:['microsoft','elyby','offline'][i%3]}}))}});document.getElementById('btn-rooms').click()}],
['Preview: notice',()=>toast('Не удалось войти в комнату: HTTP 503','error',60000)],
['Preview: confirm',()=>showConfirm({title:'Удаление версии',message:'Удалить версию <b>1.21.1</b> и освободить <b>128.7 МБ</b> места на диске?',confirmText:'Удалить',cancelText:'Отмена'})]
 ,['Preview: bundled catalog',()=>{fixtureManifestMode='bundled';return initVersions()}]
 ,['Preview: failed refresh',()=>{fixtureManifestMode='failed';return initVersions()}]
]){const b=document.createElement('button');b.textContent=label;b.onclick=action;controls.append(b)}document.body.append(controls);
</script>`;
createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost');
  let path;
  if (url.pathname === '/__manifest') {
    const data = await readFile(resolve('src-tauri/embedded/version_manifest_v2.json'));
    res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }).end(data); return;
  } else if (url.pathname.startsWith('/__themes/')) {
    const name = url.pathname.slice('/__themes/'.length);
    if (!ids.some(id => name === id+'.json' || name === id+'.png')) { res.writeHead(404).end(); return; }
    path = join(themes, name);
  } else {
    path = resolve(src, '.' + decodeURIComponent(url.pathname === '/' ? '/index.html' : url.pathname));
    if (!path.startsWith(src + sep)) { res.writeHead(403).end(); return; }
  }
  try {
    let body = await readFile(path);
    if (path === join(src, 'index.html')) body = Buffer.from(body.toString().replace('<script src="js/app.js"', fixture+'<script src="js/app.js"').replace('</body>', controls+'</body>'));
    res.writeHead(200, { 'Content-Type': types[extname(path)] || 'application/octet-stream', 'Cache-Control': 'no-store' }).end(body);
  } catch { res.writeHead(404).end(); }
}).listen(4174, '127.0.0.1', () => console.log('UI fixture preview: http://127.0.0.1:4174'));
