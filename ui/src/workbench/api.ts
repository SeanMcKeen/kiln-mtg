import type { FriendHostingInfo, FriendHostStatus, FriendInvitationInfo, FriendLobbyView, ArtifactExportOperation, LiveLogSnapshot, WorkspaceLiveLogNotification as LiveLogNotification, SessionTracePage, ToolResult, PlaySession, SessionsPage, SessionView, SessionOptions, WorkspaceRequest, WorkspaceSummary, WorkspaceService as ServiceDescriptor, HelloResult, JobsPage, Job, ValidationOperation, SpecValidationResult, GamesPage, GameRowView, LogsPage, ReportPage, ChartView, CardReportPage, DeckReportPage, ProgressPage, ReplayOperation, IndexStatus, OperationCancelResult, ServiceStopResult, WorkspaceError } from '../lib/protocol/workspace';
export type Connection = {generation:string;workspace:WorkspaceSummary;service:ServiceDescriptor;hello:HelloResult;agent_configuration:unknown};
type Results = {
  'artifacts.export':ArtifactExportOperation;
  'tools.inspect':ToolResult;
  'sessions.host.start':FriendHostingInfo; 'sessions.host.stop':FriendHostStatus; 'sessions.host.status':FriendHostStatus; 'sessions.invite':FriendInvitationInfo;
  'sessions.lobby.host':FriendLobbyView; 'sessions.lobby.view':FriendLobbyView;
  'sessions.trace':SessionTracePage; 'sessions.create':PlaySession; 'sessions.list':SessionsPage; 'sessions.view':SessionView; 'sessions.options':SessionOptions; 'sessions.mutate':PlaySession;
  'workspace.get':WorkspaceSummary; 'jobs.list':JobsPage; 'jobs.get':Job; 'jobs.submit':Job;
  'jobs.pause':Job; 'jobs.resume':Job; 'jobs.cancel':Job; 'jobs.progress':ProgressPage;
  'specs.validate':ValidationOperation; 'operations.get':ValidationOperation|ReplayOperation|ArtifactExportOperation;
  'operations.cancel':OperationCancelResult; 'games.list':GamesPage; 'games.get':GameRowView; 'logs.page':LogsPage;
  'reports.get':ReportPage; 'reports.cards':CardReportPage; 'reports.decks':DeckReportPage;
  'reports.retry':Job; 'reports.cancel':Job; 'charts.query':ChartView; 'replays.seek':ReplayOperation;
  'indexes.ensure':IndexStatus; 'service.stop':ServiceStopResult;
};
type Native = {core:{invoke:<T>(name:string,args?:Record<string,unknown>)=>Promise<T>}};
import type {GuestStart,GuestCommand,GuestStatus,GuestProfile,FriendWireResult} from '../lib/protocol/workspace';
export const guestStatus=()=>native().core.invoke<GuestStatus>('guest_status',{});
export const guestProfiles=()=>native().core.invoke<GuestProfile[]>('guest_profiles',{});
export const guestStart=(action:GuestStart)=>native().core.invoke<GuestStatus>('guest_start',{action});
export const guestLeave=(generation:string)=>native().core.invoke<GuestStatus>('guest_leave',{generation});
export const guestCommand=(generation:string,command:GuestCommand)=>native().core.invoke<FriendWireResult>('guest_command',{generation,command});
let connected:Connection|null=null;
export const nativeAvailable = () => Boolean((window as unknown as {__TAURI__?:Native}).__TAURI__);
function native():Native {
  const value=(window as unknown as {__TAURI__?:Native}).__TAURI__;
  if (!value) throw new Error('Open the Kiln desktop app to connect to a local workspace.');
  return value;
}
export function message(value:unknown):string {
  if (value instanceof Error) return value.message;
  if (typeof value==='object' && value && 'message' in value) return String((value as WorkspaceError).message);
  return String(value);
}
export function errorCode(value:unknown):string|undefined {
  return typeof value==='object' && value && 'code' in value ? String(value.code) : undefined;
}
export async function openWorkspace(path:string,dbPath:string):Promise<Connection> {
  const value=await native().core.invoke<Connection>('open_workspace',{path,dbPath:dbPath||null});
  connected=value;return value;
}
export function supports(capability:string):boolean {return connected?.hello.capabilities.includes(capability)??false;}
export function detach() { connected=null; }
export async function desktopDefaults():Promise<{workspace:string;card_db:string}>{return native().core.invoke('desktop_defaults',{});}
export async function command<M extends keyof Results>(method:M,params:Extract<WorkspaceRequest,{method:M}>['params']):Promise<Results[M]> {
  const selection=connected;
  if (!selection) throw new Error('Open a workspace first.');
  const request={protocol:'kiln-workspace/1',request_id:crypto.randomUUID(),method,params} as WorkspaceRequest;
  const result=await native().core.invoke<Results[M]>('workspace_command',{generation:selection.generation,request});
  if (connected!==selection) throw new Error('Workspace changed; refresh this view.');
  return result;
}
export async function prepared(specText:string,directory:string,profile:SpecValidationResult['profile'],signal?:AbortSignal):Promise<SpecValidationResult> {
  let operation=await command('specs.validate',{spec_text:specText,source_directory:directory,profile});
  while (operation.status==='running') {
    if (signal?.aborted) { await command('operations.cancel',{operation_id:operation.operation_id}); throw new Error('Validation cancelled.'); }
    await new Promise(resolve=>setTimeout(resolve,120));
    const next=await command('operations.get',{operation_id:operation.operation_id});
    if (!('validation' in next)) throw new Error('Unexpected preparation response.');
    operation=next;
  }
  if (operation.error) throw operation.error;
  if (!operation.validation) throw new Error('Validation did not produce a frozen input snapshot.');
  return operation.validation;
}
export function percent(value:number|null|undefined):string { return value==null?'Not recorded':`${(value*100).toFixed(1)}%`; }
export function short(value:string):string {return value.length>16?`${value.slice(0,8)}…${value.slice(-4)}`:value;}
export function saveJson(name:string,value:unknown) {saveText(name,JSON.stringify(value,null,2),'application/json');}
export function saveText(name:string,text:string,type:string) {
  const url=URL.createObjectURL(new Blob([text],{type}));
  const anchor=document.createElement('a');anchor.href=url;anchor.download=name;anchor.click();setTimeout(()=>URL.revokeObjectURL(url),1000);
}

export async function liveStart(runId:string,configuration:string,gameIndex:string):Promise<{stream_id:string;snapshot:LiveLogSnapshot}>{const selection=connected;if(!selection)throw new Error('Open a workspace first.');const result=await native().core.invoke<{stream_id:string;snapshot:LiveLogSnapshot}>('live_start',{generation:selection.generation,runId,configuration,gameIndex});if(connected!==selection)throw new Error('Workspace changed.');return result;}
export async function livePoll(streamId:string):Promise<{stream_id:string;rows:LiveLogNotification[];error?:WorkspaceError|null}>{const selection=connected;if(!selection)throw new Error('Open a workspace first.');const result=await native().core.invoke<{stream_id:string;rows:LiveLogNotification[];error?:WorkspaceError|null}>('live_poll',{generation:selection.generation,streamId});if(connected!==selection)throw new Error('Workspace changed.');return result;}
export async function liveStop(streamId:string){if(connected)await native().core.invoke('live_stop',{generation:connected.generation,streamId});}
