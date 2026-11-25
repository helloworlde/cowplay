import {h} from '../shared/dom';
import {api} from '../shared/api';
import {teslaManagement, teslaSteps, type TeslaStatus} from '../shared/tesla-management';
import {svg} from './ui';
import {app} from './app';
import './tesla.css';

type Panel = 'vehicle' | 'pair' | 'controls';
export function createTeslaSettings() {
  const element=h('div',{class:'tesla-settings',id:'tesla-settings'});
  let owner='',active=false,epoch=0;
  let widget:ReturnType<typeof teslaManagement>|null=null;
  let snapshot:TeslaStatus|null=null,paint:()=>void=()=>{};
  const panel=():Panel=>location.hash.split('/')[2]==='pair'?'pair':location.hash.split('/')[2]==='controls'?'controls':'vehicle';
  const current=(generation:number)=>active&&generation===epoch&&app.authorized&&app.view==='settings'&&app.tab==='tesla'&&app.state?.me.id===owner&&(location.hash==='#settings'||/^#settings\/tesla(?:\/|$)/.test(location.hash));
  const navigate=(next:Panel)=>{location.hash=next==='vehicle'?'settings/tesla':`settings/tesla/${next}`;};
  function hide(clear=false) {
    active=false;epoch++;widget?.dispose();widget=null;snapshot=null;paint=()=>{};element.replaceChildren();
    if(clear)owner='';
  }
  function mount() {
    const generation=++epoch;let pairDefault=false,pairRequested=false,statusAvailable=false,shown:Panel|null=null;
    const call=async(method:string,args:unknown={})=>{
      if(!current(generation))throw new Error('Tesla 管理页面已离开，请返回后重试。');
      const result=await api<Record<string, any>>(`/api/tesla/${method}`,{body:args});
      if(current(generation)&&method==='tesla_pair')pairRequested=result.pairing==='pairing'||result.pairing==='succeeded';
      return result;
    };
    widget=teslaManagement(call,value=>{
      if(!current(generation))return;
      statusAvailable=value!==null;
      if(!value){paint();return;}
      const sameVehicle=snapshot?.vin===value.vin&&snapshot?.public_key_fingerprint===value.public_key_fingerprint;
      const completed=teslaSteps(value)[1]==='已配对'&&(pairRequested||sameVehicle&&snapshot?.pairing==='pairing');
      pairRequested=false;snapshot=value;
      const vin=widget?.element.querySelector<HTMLInputElement>('#tesla-vin');
      const enabled=widget?.element.querySelector<HTMLInputElement>('#tesla-enabled');
      // Finish only this pairing flow; an old success must not dismiss a new vehicle draft.
      if(completed&&panel()==='pair'&&vin?.value.trim().toUpperCase()===value.vin&&enabled?.checked===value.enabled)navigate('vehicle');
      paint();
    });widget.element.classList.add('tesla-in-car');
    const refresh=widget.element.querySelector<HTMLButtonElement>('#tesla-refresh')!;refresh.textContent='刷新状态';
    const steps=Array.from(widget.element.querySelectorAll<HTMLElement>('.tesla-step'));
    const details=widget.element.querySelector<HTMLElement>('.tesla-details')!;
    const vin=h('span',{class:'sub-text'},'正在读取车辆…'),badge=h('span',{class:'tesla-connection'},'读取中');
    const summary=h('div',{class:'group'},h('div',{class:'row tesla-vehicle-row'},h('span',{class:'tesla-vehicle-icon'},svg('vehicle',26)),h('span',{class:'t'},h('strong',{},'Tesla 车辆'),vin),badge));
    const add=h('div',{class:'group tesla-empty'},h('h2',{},'连接你的 Tesla'),h('p',{class:'sub-text'},'添加车辆后，在这里完成配对、查看车辆读数与控制空调。'),h('button',{id:'tesla-add',type:'button',class:'tesla-primary',onclick:()=>navigate('pair')},'＋ 添加 Tesla'));
    const nav=h('div',{class:'segs wide tesla-panels',role:'tablist','aria-label':'Tesla 管理页面'},...(['vehicle','pair','controls'] as const).map(id=>h('button',{id:`tesla-panel-${id}`,type:'button',role:'tab',onclick:()=>navigate(id)},id==='vehicle'?'车辆管理':id==='pair'?'配对':'空调控制')));
    const toolbar=h('div',{class:'tesla-toolbar'},nav,h('div',{class:'tesla-toolbar-actions'},refresh));
    refresh.remove();toolbar.lastElementChild!.prepend(refresh);
    widget.element.querySelector('.tesla-head')!.remove();
    widget.element.querySelector(':scope > p.lead:not([id])')?.remove();
    widget.element.querySelector('#tesla-save')!.textContent='保存车辆';
    const back=h('button',{id:'tesla-pair-done',type:'button',class:'tesla-back',onclick:()=>navigate('vehicle')},'返回车辆管理');
    paint=()=>{
      if(!widget||!active)return;
      const current=panel();element.dataset.panel=current;
      if(shown!==current){element.closest('.s-pane')?.scrollTo(0,0);shown=current;}
      for(const button of nav.querySelectorAll('button'))button.setAttribute('aria-selected',String(button.id===`tesla-panel-${current}`));
      steps.forEach((step,index)=>{step.hidden=current==='pair'?index>1:current==='controls'?index<3:index!==2||!snapshot?.configured;});
      details.hidden=current!=='controls';summary.hidden=current==='pair'||!snapshot?.configured;add.hidden=current!=='vehicle'||!statusAvailable||!!snapshot?.configured;back.hidden=current!=='pair';
      if(snapshot){
        vin.textContent=snapshot.vin_masked??'尚未添加车辆';badge.textContent=!statusAvailable?'状态未知':snapshot.vehicle?.connected?'已连接':snapshot.enabled?'未连接':'已停用';badge.classList.toggle('connected',statusAvailable&&!!snapshot.vehicle?.connected);
        if(current==='pair'&&!snapshot.configured&&!pairDefault){const enabled=widget.element.querySelector<HTMLInputElement>('#tesla-enabled')!;enabled.checked=true;enabled.dispatchEvent(new Event('change',{bubbles:true}));pairDefault=true;}
        back.textContent=teslaSteps(snapshot)[1]==='已配对'?'完成，查看车辆':'返回车辆管理';
      }
    };
    element.replaceChildren(toolbar,summary,add,widget.element,back);paint();widget.start();
  }
  return {element,show(nextOwner:string){
    if(owner!==nextOwner){hide(true);owner=nextOwner;}
    if(!active){active=true;mount();}
    paint();return element;
  },hide};
}
