/* Real renderer + real Rust desktop bridge + independent Rust service.
 * The localhost test transport replaces only Tauri's IPC delivery. No provider calls.
 * node tools/workbench-smoke/desktop.cjs NEW_OUTPUT_DIRECTORY
 */
const fs=require('node:fs'),path=require('node:path'),os=require('node:os'),http=require('node:http'),crypto=require('node:crypto');
const {spawn,spawnSync}=require('node:child_process'),readline=require('node:readline'),assert=require('node:assert/strict');
const root=process.cwd(),output=path.resolve(process.argv[2]||'/private/tmp/kiln-desktop-smoke');
fs.mkdirSync(output,{mode:0o700});
const cache=path.join(os.homedir(),'.npm','_npx');
const modulePath=process.env.KILN_PLAYWRIGHT||fs.readdirSync(cache).map(name=>path.join(cache,name,'node_modules','playwright')).find(file=>fs.existsSync(path.join(file,'package.json')));
if(!modulePath)throw new Error('Playwright is not installed; set KILN_PLAYWRIGHT to its module directory.');
const browserType=require(modulePath)[process.env.KILN_BROWSER||'chromium'];
if(!browserType?.launch)throw new Error('KILN_BROWSER must name an installed Playwright browser.');
const token=crypto.randomBytes(32).toString('hex');
const engine=path.join(root,'target/debug/kiln'),binary=path.join(root,'ui/desktop/target/release/kiln-desktop');
const database=path.join(root,'data/cache/carddb-2026-10-20-b1903564.bin');
const workspace=path.join(output,'workspace'),secondWorkspace=path.join(output,'second-workspace');
const bridge=spawn(binary,['--stdio-bridge'],{env:{...process.env,KILN_ENGINE:engine},stdio:['pipe','pipe',fs.openSync(path.join(output,'bridge.stderr'),'w')]});
const pending=new Map(),transcript=[],errors=[];let nextId=0,connection,submitted;
readline.createInterface({input:bridge.stdout}).on('line',line=>{try{const value=JSON.parse(line);const waiter=pending.get(value.id);pending.delete(value.id);if(value.error)waiter?.reject(value.error);else waiter?.resolve(value.result);}catch(error){errors.push(String(error));}});
bridge.on('exit',code=>{for(const waiter of pending.values())waiter.reject(new Error(`bridge exited ${code}`));pending.clear();});
function invoke(command,args){const id=++nextId;transcript.push({id,command,method:args?.request?.method});return new Promise((resolve,reject)=>{const timer=setTimeout(()=>{pending.delete(id);reject(new Error('native bridge timeout'));},45000);pending.set(id,{resolve:value=>{clearTimeout(timer);if(command==='open_workspace')connection=value;if(args?.request?.method==='jobs.submit')submitted=value;resolve(value);},reject:error=>{clearTimeout(timer);reject(error);}});bridge.stdin.write(JSON.stringify({id,call:{command,args}})+'\n');});}
const dist=path.join(root,'ui/dist');
const server=http.createServer(async(request,response)=>{
  try{
    if(request.url==='/__bridge'&&request.method==='POST'){
      if(request.headers['x-kiln-test-token']!==token){response.writeHead(403);response.end();return;}
      const parts=[];let bytes=0;for await(const part of request){bytes+=part.length;if(bytes>8*1024*1024)throw new Error('test frame too large');parts.push(part);}
      const value=JSON.parse(Buffer.concat(parts));
      try{const result=await invoke(value.command,value.args);response.setHeader('Content-Type','application/json');response.end(JSON.stringify({result}));}
      catch(error){response.setHeader('Content-Type','application/json');response.end(JSON.stringify({error:typeof error==='object'&&error?.code?error:{message:String(error)}}));}return;
    }
    const url=new URL(request.url,'http://localhost');const relative=url.pathname==='/'?'index.html':decodeURIComponent(url.pathname.slice(1));const file=path.resolve(dist,relative);
    if(!file.startsWith(dist+path.sep)){response.writeHead(403);response.end();return;}
    response.setHeader('Content-Type',({'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml'})[path.extname(file)]||'application/octet-stream');
    response.end(fs.readFileSync(file));
  }catch(error){response.writeHead(500);response.end(String(error));}
});
async function main(){
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const browser=await browserType.launch({headless:true});
  const context=await browser.newContext({viewport:{width:1440,height:1000},colorScheme:'light'});
  await context.addInitScript(({token})=>{window.__TAURI__={core:{invoke:async(command,args)=>{const response=await fetch('/__bridge',{method:'POST',headers:{'Content-Type':'application/json','X-Kiln-Test-Token':token},body:JSON.stringify({command,args})});const value=await response.json();if(value.error)throw value.error;return value.result;}}};},{token});
  const page=await context.newPage();page.on('pageerror',error=>errors.push(String(error)));
  page.setDefaultTimeout(30000);
  const layouts=[];
  async function capture(name){
    for(const variant of [{width:1440,height:1000,colorScheme:'light'},{width:800,height:600,colorScheme:'light'},{width:800,height:600,colorScheme:'dark'},{width:640,height:500,colorScheme:'light'}]){
      await page.setViewportSize({width:variant.width,height:variant.height});
      await page.emulateMedia({colorScheme:variant.colorScheme,reducedMotion:'reduce'});
      await page.evaluate(async()=>{window.scrollTo(0,0);for(const field of document.querySelectorAll('textarea'))field.scrollTop=0;await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));});
      // Fixed dialogs belong to the viewport; full-page captures misleadingly show
      // uncovered content below the viewport-sized backdrop.
      const modal=await page.getByRole('dialog').count();
      await page.screenshot({path:path.join(output,`${name}-${variant.width}-${variant.colorScheme}.png`),fullPage:modal===0});
      const measured=await page.evaluate(()=>({width:innerWidth,scrollWidth:document.documentElement.scrollWidth,unlabelled:[...document.querySelectorAll('input,select,textarea')].filter(node=>!node.labels?.length&&!node.getAttribute('aria-label')&&!node.getAttribute('aria-labelledby')).length}));
      layouts.push({screen:name,...variant,...measured});
    }
    await page.setViewportSize({width:1440,height:1000});await page.emulateMedia({colorScheme:'light'});
    fs.writeFileSync(path.join(output,'layouts.json'),JSON.stringify(layouts,null,2));
  }
  try{
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    await page.getByRole('heading',{name:'Your experiments, one shared workspace.'}).waitFor();
    await capture('01-workspace');
    await page.getByLabel('Workspace directory',{exact:true}).fill(workspace);
    await page.getByLabel('Existing card database',{exact:false}).fill(database);
    await page.getByRole('button',{name:'Open workspace →',exact:true}).click();
    await page.getByRole('heading',{name:'Make every run count.'}).waitFor();
    await capture('01b-empty-runs');
    await page.getByRole('button',{name:'Search commands',exact:true}).click();await capture('01c-command-menu');await page.keyboard.press('Escape');
    await page.getByRole('button',{name:'New experiment +',exact:true}).click();
    await page.getByLabel(/^Name\s*Letters, digits/).fill('gui-end-to-end');
    const deck=fs.readFileSync(path.join(root,'tests/fixtures/decks/kinnan-verified.txt'),'utf8');
    await page.getByLabel('Deck A',{exact:true}).fill(deck);await page.getByLabel('Deck B',{exact:true}).fill(deck);
    await page.getByLabel('Games per configuration').fill('4');await page.getByLabel('Seed · exact u64').fill('18446744073709551615');
    await page.getByLabel('Local pilot').selectOption('passive');await page.getByLabel('Turn limit · global turns').fill('3');
    await capture('02a-editor');
    await page.getByRole('button',{name:'Edit raw YAML / JSON',exact:true}).click();await capture('02b-raw-editor');await page.getByRole('button',{name:'Return to form',exact:true}).click();
    await page.getByRole('button',{name:'Validate inputs',exact:true}).click();
    await page.getByRole('heading',{name:'Ready to submit'}).waitFor();
    await capture('02-validated');
    await page.getByRole('button',{name:'Run experiment',exact:true}).click();
    await page.getByRole('heading',{name:'gui-end-to-end',exact:true}).waitFor();
    await page.waitForFunction(()=>[...document.querySelectorAll('.metrics article')].some(element=>element.textContent.includes('Saved report')&&element.textContent.includes('ready')));
    assert(submitted?.run_id,'real submission acknowledgement');
    await page.locator('.bar-chart').waitFor();await capture('03-report');
    for(const section of ['Cards','Pilots & metrics','Inputs & export','Live activity']){await page.getByRole('button',{name:section,exact:true}).click();await page.waitForFunction(()=>!document.querySelector('section[aria-busy="true"]'));await capture('03-'+section.replaceAll(' ','-'));}
    await page.getByRole('button',{name:'Games',exact:true}).click();await capture('03b-games');
    await page.getByRole('button',{name:'Board & log →'}).first().click();
    await page.getByRole('heading',{name:'Original-choice replay'}).waitFor();
    await page.getByText('State hash',{exact:false}).waitFor();
    await page.getByLabel('Replay speed',{exact:true}).selectOption('250');await page.getByRole('button',{name:'Play replay',exact:true}).click();
    await page.waitForFunction(()=>{const offset=document.querySelector('.board-view')?.textContent.match(/(\d+)\/52 choices/);return offset&&Number(offset[1])>=2;});
    await page.getByRole('button',{name:'Pause replay',exact:true}).click();const paused=await page.locator('.board-view').innerText();await page.waitForTimeout(500);assert.equal(await page.locator('.board-view').innerText(),paused);
    await capture('04-playback-paused');await page.getByLabel('Global turn',{exact:true}).fill('2');await page.getByRole('button',{name:'Jump to turn',exact:true}).click();await page.locator('.board-view h2').filter({hasText:/^Turn 2 /}).waitFor();await page.getByLabel('Replay step',{exact:true}).selectOption('PrecombatMain');await page.getByRole('button',{name:'Jump to turn',exact:true}).click();await page.locator('.board-view h2').filter({hasText:'PrecombatMain'}).waitFor();await capture('04b-step-navigation');
    await page.getByRole('button',{name:'End',exact:true}).click();
    await page.getByRole('button',{name:'Next choice',exact:true}).waitFor({state:'visible'});
    await page.waitForFunction(()=>document.querySelector('.board-view')?.textContent.includes('52/52 choices'));
    await page.getByLabel('Search',{exact:true}).fill('Priority');
    await page.waitForTimeout(500);
    await capture('04-original-replay');
    await page.getByRole('button',{name:'Deck library',exact:true}).click();
    await page.getByLabel('Deck name',{exact:true}).fill('Verified Kinnan');await page.getByLabel('Decklist',{exact:true}).fill(deck);
    await page.getByRole('button',{name:'Save new version',exact:true}).click();
    await capture('04b-deck-library');
    await page.getByRole('button',{name:'Use in experiment',exact:true}).click();
    assert.equal(await page.getByLabel('Deck A',{exact:true}).inputValue(),deck);
    await page.getByRole('button',{name:'Terminal agents',exact:true}).click();
    await page.getByRole('heading',{name:'Bring your terminal agent.'}).waitFor();
    await capture('05-agents');
    await page.getByRole('button',{name:'Play',exact:true}).click();await page.getByRole('button',{name:'Start local play',exact:true}).waitFor();await page.waitForFunction(()=>[...document.querySelectorAll('button')].some(button=>button.textContent==='Start local play'&&!button.disabled));await capture('06-play-setup');
    await page.getByRole('button',{name:'Start local play',exact:true}).click();await page.getByRole('heading',{name:'Next decision',exact:true}).waitFor();await capture('06b-play-concealed');
    await page.getByRole('button',{name:'Reveal current seat & legal choices',exact:true}).click();await page.locator('.legal-options button').first().waitFor();await capture('06c-play-options');
    await page.getByRole('button',{name:'Judge & tools',exact:true}).click();
    await page.getByRole('button',{name:'Inspect card',exact:true}).click();await page.locator('.oracle-text').first().waitFor();await capture('07-card');
    await page.getByRole('button',{name:'Judge scenarios',exact:true}).click();await page.getByRole('button',{name:'Run judge analysis',exact:true}).click();await page.getByText('Scenario expectations held',{exact:false}).waitFor();await capture('07b-judge');
    await page.getByRole('button',{name:'Playbooks',exact:true}).click();await capture('07c-playbooks');
    await page.getByRole('button',{name:'Reference observations',exact:true}).click();await page.getByRole('button',{name:'Import counted observations',exact:true}).click();await page.locator('tbody tr').first().waitFor();await capture('07d-reference');
    await page.getByRole('button',{name:'Installed data',exact:true}).click();await page.getByText('Cards in database',{exact:false}).waitFor();await capture('07e-data');
    const oldGeneration=connection.generation;
    await page.getByRole('button',{name:'Workspace settings',exact:true}).click();
    await capture('08-settings');
    await page.getByLabel('Directory',{exact:true}).fill(secondWorkspace);
    await page.getByRole('button',{name:'Open workspace',exact:true}).click();
    await page.getByRole('heading',{name:'Make every run count.'}).waitFor();
    await page.getByRole('heading',{name:'No runs here yet.'}).waitFor();
    await assert.rejects(invoke('workspace_command',{generation:oldGeneration,request:{protocol:'kiln-workspace/1',request_id:crypto.randomUUID(),method:'workspace.get',params:{}}}),cause=>cause.code==='OPERATION_CANCELLED');
    assert.equal(errors.length,0,errors.join('\n'));
    assert(layouts.every(row=>row.scrollWidth<=row.width&&row.unlabelled===0),'Inspect layouts.json for page overflow or unlabelled fields');
    fs.writeFileSync(path.join(output,'summary.json'),JSON.stringify({passed:true,run_id:submitted.run_id,checks:['actual renderer and Rust IPC operations','workspace autostart','validated max-u64 seeded submission','completed report and original game navigation','saved-choice end replay','recorded playback and indexed turn/step navigation','server log search','immutable deck library draft reuse','external agent setup','workspace isolation and stale generation rejection'],page_errors:errors},null,2));
    console.log('Desktop renderer/service checks passed:',output);
  }catch(error){
    await page.screenshot({path:path.join(output,'failure-screen.png'),fullPage:false}).catch(()=>{});
    await page.content().then(html=>fs.writeFileSync(path.join(output,'failure-page.html'),html)).catch(()=>{});
    throw error;
  }finally{await browser.close();bridge.stdin.end();server.close();for(const folder of [workspace,secondWorkspace])if(fs.existsSync(folder))spawnSync(engine,['service','stop','--workspace',folder,'--json'],{encoding:'utf8'});fs.writeFileSync(path.join(output,'transcript.json'),JSON.stringify(transcript,null,2));}
}
main().catch(error=>{fs.writeFileSync(path.join(output,'failure.json'),JSON.stringify({passed:false,error:String(error),stack:error.stack,browser:process.env.KILN_BROWSER||'chromium'},null,2));console.error(error);bridge.kill('SIGTERM');server.close();process.exitCode=1;});
