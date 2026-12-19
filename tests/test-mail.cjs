/* Depuis la racine de bjmpc-mail : node chemin/vers/test-mail.cjs */
const fs = require('node:fs'), vm = require('node:vm'), assert = require('node:assert/strict');
const src = fs.readFileSync('ui/app.js','utf8');
const parts = ['loadMessages','openMessage','renderDrafts','deleteCurrent'].map(name=>{
  const start = src.indexOf('async function '+name+'(');
  assert.ok(start >= 0);
  return src.slice(start,src.indexOf('\n}',start)+2);
});
const tests = {
  async lecture(c,q){
    const a=c.openMessage(1), b=c.openMessage(2);
    q[1].resolve({id:2,seen:true}); await b;
    q[0].resolve({id:1,seen:false}); await a;
    assert.equal(c.S.current.id,2);assert.equal(q.length,2);
  },
  async liste(c,q){
    const a=c.loadMessages(),b=c.loadMessages();
    q[1].resolve([{id:2}]);await b;q[0].resolve([{id:1}]);await a;
    assert.equal(c.S.messages[0].id,2);
  },
  async brouillons(c,q){
    c.S.sel.kind='drafts'; const a=c.loadMessages();
    c.S.sel.kind='folder';const b=c.loadMessages({keepSelection:false});
    q[1].resolve([]);await b;q[0].resolve([]);await a;
    assert.equal(c.$('#msgs').innerHTML,'liste');
  },
  async dossier(c,q){
    const a=c.openMessage(1),b=c.loadMessages({keepSelection:false});
    q[1].resolve([]);await b;q[0].resolve({id:1,seen:true});await a;
    assert.equal(c.S.current,null);
  },
  async suppression(c,q){
    c.S.current={id:3};const op=c.deleteCurrent();
    q.forEach(x=>x.resolve({seen:true}));await op;
    assert.equal(c.S.messages.length,2);assert.equal(q.length,0);
  }
};
(async()=>{for(const [name,test] of Object.entries(tests)){
  const q=[], dom={},noop=()=>{};
  const c={S:{sel:{kind:'folder'},messages:[{id:1},{id:2}],search:'',current:null},
    api:(method)=>new Promise(resolve=>q.push({method,resolve})), $:s=>dom[s]??={}, $$:()=>[],
    listTitle:noop,currentQuery:noop,renderReader:noop,toast:noop,loadFolders:noop,
    renderList:()=>{c.$('#msgs').innerHTML='liste'}};
  vm.runInNewContext(src.split('\n').filter(l=>l.startsWith('let listRequest =')).join('\n')+'\n'+parts.join('\n'),c);
  try{await test(c,q);console.log('OK',name)}catch(e){console.error('ÉCHEC',name,e.message);process.exitCode=1}
}})();
