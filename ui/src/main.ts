import { mount } from 'svelte';
const target = document.getElementById('app');
if (!target) throw new Error('Missing app mount target');
async function start(element:HTMLElement) {
  if (location.hash==='#lab'||location.hash==='#benchmark') {
    const [{default:Lab}]=await Promise.all([import('./lab/Lab.svelte'),import('./lab/style.css')]);
    mount(Lab,{target:element});
  } else {
    const [{default:Workbench}]=await Promise.all([import('./workbench/Workbench.svelte'),import('./workbench/style.css')]);
    mount(Workbench,{target:element});
  }
}
void start(target).catch(error=>{target.textContent=`Kiln could not start: ${String(error)}`;});
