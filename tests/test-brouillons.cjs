const assert=require('node:assert/strict'), vm=require('node:vm');
const src=require('node:fs').readFileSync('ui/app.js','utf8');
function setup(api) {
  const handlers={}, dom={}, noop=()=>{}, box={addEventListener:(name,fn)=>handlers[name]=fn};
  let timer;
  const c={api, structuredClone, icon:noop,accById:noop,protoLong:noop,esc:String,fmtHM:noop,
    S:{accounts:[{id:1}],sel:{}}, toast:noop,loadFolders:noop,loadMessages:noop,
    overlay:()=>box,closeOverlay:()=>c.closed=true,closed:false,debounce:fn=>fn,
    $:key=>dom[key]??={value:'',addEventListener:noop},setTimeout:(fn,t)=>{if(t===2000)timer=fn;return fn},
    clearTimeout:fn=>{if(timer===fn)timer=null}};
  vm.runInNewContext(src.slice(src.indexOf('function openCompose('),src.indexOf('function protoLong(')),c);
  c.openCompose({});c.$('#c-cc').value='test@example.invalid';
  return {c,box,edit:handlers.input,tick:()=>timer?.(),click:key=>handlers.click({target:{closest:()=>({dataset:{c:key}})}})};
}
(async()=>{
  let t=setup(async()=>{throw Error('disque')});
  t.edit();await t.tick();assert.match(t.c.$('#c-info').textContent,/Échec/);
  await t.click('close');assert.equal(t.c.closed,false);assert.equal(t.box.inert,false);
  console.log('OK échec de sauvegarde et fermeture avec Cc seul');
  let unlock;const ids=[];
  t=setup(async(m,p)=>{ids.push(p.id);return ids.length===1?new Promise(r=>unlock=r):42});
  t.edit();const save=t.tick();await Promise.resolve();const close=t.click('close');
  unlock(42);await Promise.all([save,close]);assert.deepEqual(ids,[null,42]);assert.ok(t.c.closed);
  console.log('OK fermeture pendant sauvegarde');
  const ops=[];t=setup(async m=>ops.push(m));t.edit();await t.click('send');await t.tick();
  assert.deepEqual(ops,['send']);assert.ok(t.c.closed);console.log('OK envoi avant temporisation');
})().catch(e=>{console.error(e);process.exitCode=1});
