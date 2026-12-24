<script lang="ts">
  import {onMount,onDestroy,untrack} from 'svelte';
  import type {PlaySession,FriendLobbyView,FriendHostingInfo,FriendInvitationInfo,FriendHostParams,FriendListenParams,FriendHostAction,FriendInviteRole} from '../../lib/protocol/workspace';
  import {command,message,errorCode} from '../api';
  let {session,workspaceId}:{session:PlaySession;workspaceId:string}=$props();
  let lobby=$state<FriendLobbyView|null>(null),hosting=$state<FriendHostingInfo|null>(null);
  let statusError=$state(''),error=$state(''),busy=$state(false),loaded=$state(false),remote=$state<number[]>([]),address=$state('127.0.0.1:0');
  let invitation=$state<FriendInvitationInfo|null>(null),revealSecret=$state(false);
  type Pending={kind:'lobby';params:FriendHostParams}|{kind:'listen';params:FriendListenParams};
  let pending=$state<Pending|null>(null);
  const storage=untrack(()=>`kiln.host.${workspaceId}.${session.session_id}`);
  let checking=$state(false);
  let destroyed=false,epoch=0;
  const ended=$derived(session.state==='complete'||session.state==='abandoned');
  const canStart=$derived(lobby?.phase==='lobby'&&lobby.seats.every(seat=>seat.ready&&(!seat.remote||seat.connected)));
  function persist(){try{if(pending)localStorage.setItem(storage,JSON.stringify(pending));else localStorage.removeItem(storage);}catch{throw new Error('Could not save the host action receipt.');}}
  async function refresh(){
    if(checking||busy||destroyed)return;checking=true;const version=epoch;
    try{
      const status=await command('sessions.host.status',{session_id:session.session_id});
      let next:FriendLobbyView|null=null;
      try{next=await command('sessions.lobby.view',{session_id:session.session_id});}catch(cause){if(errorCode(cause)!=='INVALID_TRANSITION')throw cause;}
      if(destroyed||version!==epoch)return;
      hosting=status.hosting??null;lobby=next;loaded=true;statusError='';
    }catch(cause){if(!destroyed&&version===epoch)statusError=message(cause);}finally{checking=false;}
  }
  async function recover(){
    if(!pending||busy||destroyed)return;busy=true;error='';++epoch;
    try{
      if(pending.kind==='lobby')lobby=await command('sessions.lobby.host',pending.params);
      else hosting=await command('sessions.host.start',pending.params);
      if(destroyed)return;
      pending=null;persist();
    }catch(cause){if(!destroyed){error=message(cause);if(['VALIDATION_FAILED','REVISION_CONFLICT','INVALID_TRANSITION','CONTROLLER_REQUIRED'].includes(errorCode(cause)??'')){pending=null;persist();}}}
    finally{busy=false;if(!destroyed)void refresh();}
  }
  function host(input:FriendHostAction){
    if(busy||pending)return;
    pending={kind:'lobby',params:{session_id:session.session_id,expected_session_revision:session.revision,expected_lobby_revision:lobby?.lobby_revision??null,idempotency_key:crypto.randomUUID(),input}};
    try{persist();void recover();}catch(cause){pending=null;error=message(cause);}
  }
  function listen(){
    if(busy||pending)return;
    pending={kind:'listen',params:{session_id:session.session_id,expected_session_revision:session.revision,bind_address:address,idempotency_key:crypto.randomUUID()}};
    try{persist();void recover();}catch(cause){pending=null;error=message(cause);}
  }
  async function stop(){
    if(!hosting||busy||pending)return;busy=true;error='';++epoch;
    try{const result=await command('sessions.host.stop',{session_id:session.session_id,hosting_id:hosting.hosting_id});if(!destroyed){hosting=result.hosting??null;invitation=null;revealSecret=false;}}
    catch(cause){if(!destroyed)error=message(cause);}finally{busy=false;if(!destroyed)void refresh();}
  }
  async function invite(viewer:FriendInviteRole){
    if(busy||pending)return;busy=true;error='';invitation=null;revealSecret=false;
    try{const value=await command('sessions.invite',{session_id:session.session_id,viewer});if(!destroyed)invitation=value;}
    catch(cause){if(!destroyed)error=message(cause);}finally{busy=false;}
  }
  onMount(()=>{
    try{const saved=JSON.parse(localStorage.getItem(storage)??'null');if(saved&&['lobby','listen'].includes(saved.kind)&&saved.params?.session_id===session.session_id&&saved.params?.idempotency_key)pending=saved;}catch{error='Saved host receipt could not be read.';}
    void refresh();const timer=setInterval(()=>void refresh(),2500);return()=>clearInterval(timer);
  });
  onDestroy(()=>{destroyed=true;++epoch;invitation=null;revealSecret=false;});
</script>
<section class="panel" aria-label="Friends on LAN">
  <h2>Friends on LAN</h2>
  <p>Reserve human seats, wait for everyone to connect and ready up, then explicitly start play.</p>
  {#if statusError}<p class="notice error" role="alert">{statusError} <button disabled={checking||busy} onclick={refresh}>Retry host status</button></p>{/if}
  {#if error}<p class="notice error" role="alert">{error}</p>{/if}
  {#if pending}<div class="notice">A host action is awaiting acknowledgement. <button disabled={busy} onclick={recover}>Recover original host action</button></div>{/if}
  {#if !loaded}<p>Loading host status…</p>
  {:else if !lobby}
    <fieldset disabled={busy||!!pending||ended}><legend>Seats reserved for friends</legend>
      {#each session.assignments as assignment}<label><input type="checkbox" value={assignment.seat} bind:group={remote} disabled={assignment.controller!=='human'}/> Seat {assignment.seat+1} · {assignment.controller.replaceAll('_',' ')}</label>{/each}
    </fieldset>
    <button disabled={busy||!!pending||ended||session.assignments.some(item=>item.controller==='external_agent')} onclick={()=>host({action:'open',remote_seats:remote})}>Open friend lobby</button>
    <p class="muted">Use human controllers for friends. A hosted game supports humans and saved Rust pilots.</p>
  {:else}
    <p>Lobby: {lobby.phase}{lobby.waiting_for_seat!=null?` · Waiting for seat ${lobby.waiting_for_seat+1}`:''}</p>
    <ul>{#each lobby.seats as seat}<li>Seat {seat.seat+1} · {seat.remote?(seat.connected?'Connected friend':'Waiting for friend'):'Local'} · {seat.ready?'Ready':'Not ready'}
      {#if lobby.phase==='lobby'&&!seat.remote&&seat.controller==='human'}<button disabled={busy||!!pending} onclick={()=>host({action:'ready',seat:seat.seat,assignment_revision:seat.assignment_revision,ready:!seat.ready})}>{seat.ready?'Unready':'Ready'} seat {seat.seat+1}</button>{/if}
      {#if seat.remote&&!ended}<button disabled={busy||!!pending||!hosting} onclick={()=>invite({role:'seat',seat:seat.seat,assignment_revision:seat.assignment_revision})}>Invite seat {seat.seat+1}</button>{/if}
    </li>{/each}</ul>
    {#if lobby.phase==='lobby'}<button class="primary" disabled={busy||!!pending||!canStart} onclick={()=>host({action:'start'})}>Start friend game</button>{/if}
    {#if hosting}
      <p>Listening at <code>{hosting.address}</code></p>
      <p class="muted">This listener has a temporary identity. After stopping or restarting, friends must approve its new full fingerprint through a trusted conversation.</p>
      <label>Host certificate fingerprint<textarea readonly rows="2" value={hosting.root_sha256}></textarea></label>
      <details><summary>Public connection details</summary><label>Connection JSON · contains no invitation<textarea readonly rows="5" value={JSON.stringify(hosting)}></textarea></label></details>
      <button disabled={busy||!!pending} onclick={()=>invite({role:'spectator'})}>Invite spectator</button>
      <button disabled={busy||!!pending} onclick={stop}>Stop LAN listener</button>
      <p class="muted">Stopping disconnects friends and keeps the saved game.</p>
    {:else}
      <label>Host IP and port<input bind:value={address} disabled={busy||!!pending}/></label>
      <p class="muted">Enter this computer’s concrete LAN IP and port, for example 192.168.1.20:7443. The default loopback address is only for this computer; port 0 chooses an available port.</p>
      <button disabled={busy||!!pending} onclick={listen}>Start LAN listener</button>
    {/if}
    {#if invitation}<div class="notice"><p>Invitation created. Expires {new Date(Number(invitation.expires_at_unix)*1000).toLocaleString()}. Share privately with the intended friend.</p>
      {#if revealSecret}<label>Private invitation token<textarea readonly rows="2" value={invitation.secret}></textarea></label><button onclick={()=>{invitation=null;revealSecret=false;}}>Dismiss invitation</button>
      {:else}<button onclick={()=>revealSecret=true}>Reveal private invitation</button>{/if}
      <p class="muted">This token is shown here only. It is cleared when you leave this session.</p>
    </div>{/if}
  {/if}
</section>

<style>
  fieldset{display:flex;flex-wrap:wrap;gap:8px 20px;border:1px solid var(--line);border-radius:7px;padding:12px;margin:0 0 16px;min-width:0}
  legend{padding:0 6px}
  fieldset label{flex-direction:row;align-items:center;gap:10px;min-height:44px;margin:0}
  input[type=checkbox]{width:20px;height:20px;min-height:20px;padding:0;flex:none;accent-color:var(--accent)}
  ul{list-style:none;padding:0;display:grid;gap:12px}
  li{display:flex;flex-wrap:wrap;align-items:center;gap:10px;overflow-wrap:anywhere}
</style>
