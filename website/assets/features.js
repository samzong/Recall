import {terminal,bindTerminal,draw,minColumnsWidth} from './terminal.js'
import {mark} from './brands.js'
import {menu,panelContent,hosts,register} from './showcase.js'
import {frames} from './usage.js'

const repo='https://github.com/recall-org/Recall'
const aliases={resume:'handoff',sync:'remote-sync','file-history':'history',file_history:'history'}
const map={command:'quick-commands',install:'get-recall',commands:'quick-commands'}
export function destination(hash){
 if(!hash){
   const first=document.getElementById('tab-features')
   if(first)activate(first)
   return document.getElementById('stage')
 }
 const key=aliases[hash]||hash
 const tab=document.getElementById('tab-'+key)
 if(tab){
   activate(tab)
   return document.getElementById('workbench')
 }
 return document.getElementById(map[hash])
}
const ext=(url,label,icon)=>`<a href="${url}" target="_blank" rel="noreferrer">${label}${icon('external',14)}</a>`
function choices(key,options,label){
 return `<div class="choices" role="group" aria-label="${label}">${options.map((v,i)=>`<button data-key="${key}" data-value="${i}" aria-pressed="${i===0}">${v}</button>`).join('')}</div>`
}

function usage(t,icon){
 return `<section class="report tape" aria-label="${t('用量实录','Usage recording')}">
  <div class="strip">
   <div class="session-title">${icon('terminal',18)}<strong>recall usage</strong></div>
   <div class="film" data-short="${t('示例','Sample')}">${t('终端实录 · 示例会话','Terminal recording · sample sessions')}</div>
   <span class="pan-hint">${t('示例 · 左右滑动','Demo · Swipe ↔')}</span>
   <div class="controls">${choices('report',['Tokens','Projects','Skills'],t('切换报表','Choose a report'))}
     <button class="cycle" aria-label="${t('切换报表','Next report')}" title="${t('切换报表','Next report')}"><kbd>m</kbd></button>
   </div>
   <a href="#usage">${t('用量指南','Usage guide')}${icon('arrow',15)}</a>
  </div>
  <div class="viewport" tabindex="0" role="group" aria-label="${t('按 m 切换用量视图','Press m to change the view')}"><canvas width="1060" height="335" aria-hidden="true"></canvas><pre class="transcript"></pre></div>
 </section>`
}

function workbench(t,icon){
 const items=menu(t,icon)
 const content={features:terminal(t,icon),usage:usage(t,icon),...panelContent(t,icon,choices)}
 const tab=([id,symbol,label,short],i)=>`<button role="tab" id="tab-${id}" data-panel="${id}" aria-selected="${!i}" aria-controls="panel-${id}" tabindex="${i?-1:0}">
   ${symbol}<span>${label}</span>${short?`<span class="compact">${short}</span>`:''}
   ${icon('down',14)}
  </button>`
 return `<div id="workbench" class="fx-row">
  <div class="capabilities" role="tablist" aria-orientation="vertical" aria-label="${t('功能','Features')}">${items.map(tab).join('')}</div>
  ${items.map(([id],i)=>`<div id="panel-${id}" class="feature-view" role="tabpanel" aria-labelledby="tab-${id}" ${i?'hidden':''}>${content[id]}</div>`).join('')}
 </div>`
}

function quickCommands(t,icon,command){
 const sources=[['',t('全部工具','All tools')],['codex','Codex'],['claude','Claude Code']]
 const row=(title,url,content)=>`<div class="snippet"><a href="#${url}">${title}${icon('arrow',15)}</a><div>${content}</div></div>`
 return `<section class="fx-row quick" id="quick-commands">
  <div class="quick-title"><h2>${icon('terminal',21)}${t('命令速查','Command reference')}</h2>
   <p>${t('分享或交接前，把 <code>ID</code> 换成第一条命令列出的会话编号。','For sharing and handoff, replace <code>ID</code> with a session ID from the first command.')}</p></div>
  ${row(t('列出本机最近的 10 段对话','List the last 10 local sessions'),'session-list',command('recall session list --local-only --project all --limit 10'))}
  ${row(t('按项目比较近 7 天用量','Compare project usage over 7 days'),'usage/2',
    choices('usage',sources.map(([key,name])=>(key?mark(key,16):'')+name),t('选择工具','Select tool'))+
    sources.map(([id],i)=>`<div data-state="usage" data-value="${i}" ${i?'hidden':''}>${command('recall usage --projects --time 7d'+(id?' --source '+(id==='claude'?'claude-code':id):''))}</div>`).join(''))}
  ${row(t('检查远程存储配置','Inspect the remote configuration'),'remote-sync/2',command('recall remote status'))}
  ${row(t('在本机生成分享预览','Save a local HTML preview'),'session-share',
    '<p class="preview-note">'+t('请在私人目录中使用新文件名。已有的 <code>preview.html</code> 会被覆盖。','Use a new filename in a private folder. Recall overwrites <code>preview.html</code> if it already exists.')+'</p>'+
    command('recall session share --id ID --dry-run --output preview.html'))}
  ${row(t('预览交给 Codex 的内容','Preview the handoff to Codex'),'session-handoff',command('recall session handoff --id ID --to codex --print-prompt'))}
  ${row(t('预览 MCP 注册命令','Preview MCP registration'),'file-history',hosts.map(([id],i)=>`<div data-state="agent" data-value="${i}" ${i?'hidden':''}>${command(register(id)+' --dry-run')}</div>`).join(''))}
 </section>`
}

export function features(t,icon,command){
 return `<div class="wrap center">${workbench(t,icon)}${quickCommands(t,icon,command)}
 <div class="fx-row begin" id="get-recall"><div><h2>${t('在自己的终端试试','Try Recall in your terminal')}</h2><p>macOS · Linux · Windows</p></div>
  <div><a href="#install">${t('安装与首次搜索','Install and search')}${icon('arrow',16)}</a>${ext(repo+'/releases/latest',t('下载稳定版','Download release'),icon)}</div></div></div>`
}
function activate(tab){
 const list=tab.parentElement
 for(const item of list.children){
   const active=item===tab
   item.setAttribute('aria-selected',String(active))
   item.tabIndex=active?0:-1
   document.getElementById(item.getAttribute('aria-controls')).hidden=!active
 }
}

const states={}
export function bindFeatures(root,signal,t,remember){
 const select=bindTerminal(root.querySelector('#find-matches'),t,signal)
 const rail=root.querySelector('.capabilities')
 const tabs=[...rail.children]
 const report=root.querySelector('.report')
 const viewport=report.querySelector('.viewport')
 function render(){
   if(!viewport.clientWidth)return
   report.toggleAttribute('data-pan',viewport.clientWidth<minColumnsWidth)
   const rows=frames[states.report||0]
   draw(viewport.firstElementChild,[rows.map((_,i)=>i),-1,-1],rows)
 }
 const observer=new ResizeObserver(render)
 observer.observe(viewport)
 signal.addEventListener('abort',()=>observer.disconnect(),{once:true})
 document.fonts.load('500 16px Plex').then(()=>{if(!signal.aborted)render()})
 function choose(key,value){
   states[key]=value
   for(const btn of root.querySelectorAll(`[data-key="${key}"]`))btn.setAttribute('aria-pressed',String(+btn.dataset.value===value))
   for(const part of root.querySelectorAll(`[data-state="${key}"]`))part.hidden=+part.dataset.value!==value
   if(key==='report')render()
 }
 for(const [key,value] of Object.entries(states))choose(key,value)
 const cycle=()=>choose('report',((states.report||0)+1)%frames.length)
 report.querySelector('.cycle').addEventListener('click',cycle,{signal})
 root.querySelector('#workbench').addEventListener('keydown',e=>{
    if(report.clientWidth&&!e.altKey&&!e.metaKey&&!e.ctrlKey&&e.key.toLowerCase()==='m')cycle()
 },{signal})
 function setTab(tab,reveal=true){
   if(tab.tabIndex!==0){
     activate(tab)
     remember(tab.dataset.panel)
   }
   if(!reveal||!compact.matches)return
   const board=rail.parentElement
   const bounds=board.getBoundingClientRect()
   if(bounds.bottom>innerHeight||bounds.top<document.querySelector('header').offsetHeight){
     board.scrollIntoView({block:'start',behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'instant':'smooth'})
   }
 }
 const compact=matchMedia('(max-width: 960px)')
 const orientation=()=>rail.setAttribute('aria-orientation',compact.matches?'horizontal':'vertical')
 orientation()
 compact.addEventListener('change',orientation,{signal})
 rail.addEventListener('keydown',e=>{
   const tab=e.target.closest('[role=tab]')
   if(!tab||e.metaKey||e.ctrlKey||e.altKey)return
   const step=compact.matches?3:1
   const at=tabs.indexOf(tab)
   const offset={ArrowRight:1,ArrowLeft:-1,ArrowUp:-step,ArrowDown:step,Home:-at,End:tabs.length-1-at}[e.key]
   if(offset===undefined)return
   e.preventDefault()
   const next=tabs[(at+tabs.length+offset)%tabs.length]
   setTab(next)
   next.focus({preventScroll:true})
 },{signal})
 root.addEventListener('click',e=>{
    const tab=e.target.closest('[role=tab]')
    if(tab)setTab(tab)
    const button=e.target.closest('[data-key]')
    if(button)choose(button.dataset.key,+button.dataset.value)
 },{signal})
 document.getElementById('intro').addEventListener('click',e=>{
   if(e.target.closest('[data-tool]'))setTab(tabs[0],false)
 },{signal})
 return select
}
