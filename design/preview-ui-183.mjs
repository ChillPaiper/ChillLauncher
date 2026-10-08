// Test-only IPC and release fixtures; no authentication, game, adapter or installer runs.
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';
let source = await readFile('design/preview-language-173.mjs', 'utf8');
source = source.replace(".listen(4174,", ".listen(4179,").replace('127.0.0.1:4174', '127.0.0.1:4179');
source = source.replace('right:12px;top:50px;z-index:9999;display:flex;gap:6px', 'right:4px;top:50px;z-index:9999;display:flex;flex-direction:column;width:150px;gap:6px');
source = source.replaceAll("'spring','summer'", "'spring','summer','end'").replaceAll("'spring', 'summer'", "'spring', 'summer', 'end'");
source = source.replace("if(name==='list_accounts'||name==='list_mods')return [];", "if(name==='list_accounts')return [];if(name==='list_mods')return [{name:'Example resource with a longer name',filename:'example.jar',size:524288,enabled:true,loader:'forge'},{name:'Second resource',filename:'second.jar.disabled',size:98304,enabled:false}];");
source = source.replace("let fixtureManifestMode='network';", `let fixtureManifestMode='network';
let fixtureUpdateMode=new URL(location.href).searchParams.get('update')||'current';
let fixtureSourceFailure=false;
const fixtureCalls=[];
function fixtureLog(name,args){fixtureCalls.push({name,args});const el=document.getElementById('fixture-log');if(el)el.textContent=JSON.stringify(fixtureCalls);}
`);
source = source.replace("invoke:async(name,{id}={})=>{", "invoke:async(name,args={})=>{ const {id}=args;fixtureLog(name,args);");
source = source.replace("if(name==='set_download_source')return null;", `if(name==='set_download_source'){if(fixtureSourceFailure)throw Error('Fixture source failure');return null;}
if(name==='check_launcher_update'){if(fixtureUpdateMode==='offline')throw Error('Fixture offline');return {currentVersion:'1.8.3',available:fixtureUpdateMode==='old',release:{version:fixtureUpdateMode==='old'?'1.8.3':'1.8.3'}};}
if(name==='install_launcher_update')throw Error('Fixture blocked installer execution');
if(name==='delete_theme')return null;
if(name==='validate_game_directory')return null;
if(name==='remember_game_directory')return null;
if(name==='search_curseforge')return {data:[{id:238222,slug:'jei',name:'Just Enough Items (JEI)',summary:'Catalog fixture for UI verification',authors:[{name:'mezz'}],downloadCount:1000000,categories:[{name:'Utility'}],allowModDistribution:true,links:{websiteUrl:'https://www.curseforge.com/minecraft/mc-mods/jei'} }]};
if(name==='install_curseforge')return null;
if(name==='download_theme')return (await fetch('/__themes/'+id+'.json')).json();
`);
source = source.replace("const controls=document.createElement('div');", "const log=document.createElement('pre');log.id='fixture-log';log.hidden=true;log.textContent=JSON.stringify(fixtureCalls);document.body.append(log);const controls=document.createElement('div');");
source = source.replace("['Preview: room',", "['Fixture: source failure',()=>{fixtureSourceFailure=!fixtureSourceFailure}],['Fixture: newer release',()=>{fixtureUpdateMode='old'}],['Fixture: current release',()=>{fixtureUpdateMode='current'}],['Fixture: offline',()=>{fixtureUpdateMode='offline'}],['Preview: room',");
source = source.replace("if(name==='get_installed_versions')return {'1.21.1':{installed:true,vanilla:true,forge:true}};", "if(name==='get_installed_versions')return {'1.16.5':{installed:true,vanilla:true,forge:true},'1.21.1':{installed:true,vanilla:true,forge:true,fabric:true}};");
source = source.replace("{id:'1.7.10',type:'release'", "{id:'1.16.5',type:'release',url:'https://example.invalid/1.16.5.json'},{id:'1.7.10',type:'release'");
source = source.replace("if(name==='fetch_loader_availability')return {minecraft:'1.21.1',loaders:{forge:{version:'52.1.14'}}};", "if(name==='fetch_loader_availability'){await new Promise(resolve=>setTimeout(resolve,500));return {minecraft:args.mcVersion,loaders:{forge:{version:args.mcVersion==='1.16.5'?'36.2.42':'52.1.14'},fabric:{version:'0.16.10'}}};}");
// Execute only this locally controlled preview server module.
source = source.replace('document.body.append(controls);', "controls.style.display='none';document.body.append(controls);");
const url = 'data:text/javascript;base64,' + Buffer.from(source).toString('base64');
await import(url);
