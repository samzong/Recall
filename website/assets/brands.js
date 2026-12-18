export const names={
 claude:'Claude Code',codex:'Codex',opencode:'OpenCode',gemini:'Gemini CLI',cursor:'Cursor',copilot:'Copilot CLI',
 amp:'Amp',agy:'Antigravity CLI',agydesktop:'Antigravity desktop',cherrystudio:'Cherry Studio',cline:'Cline',
 codebuddy:'CodeBuddy',codewhale:'CodeWhale',copilotchat:'Copilot Chat',crush:'Crush',deepseek:'DeepSeek Harness',devin:'Devin',
 droid:'Droid',gjc:'GJC',goose:'Goose',grok:'Grok',junie:'JetBrains Junie',kilo:'Kilo Code',kimchi:'Kimchi',
 kimi:'Kimi Code',kiro:'Kiro',minimax:'MiniMax Code',xiaomimimo:'MiMo Code',mistralvibe:'Mistral Vibe',muse:'Muse Code',
 omp:'OMP',openclaude:'OpenClaude',openhands:'OpenHands',pi:'Pi',primeagent:'Prime Agent',qodercli:'Qoder CLI',qwen:'Qwen Code',
 roo:'Roo',rxagent:'rx-agent',senpi:'Senpi',trae:'TRAE CLI',warp:'Warp',zcode:'ZCode',zedindustries:'Zed'
}
const alias={openclaude:'claude',senpi:'pi',copilotchat:'copilot',agydesktop:'agy'}
const logoId=id=>alias[id]||id
const groups=Object.groupBy(Object.keys(names),logoId)
const ids=Object.keys(groups)
export const mark=(id,size=24,alt='')=>`<img class="brand-mark" src="./assets/${id==='recall'?'recall':'marks/'+logoId(id)}.svg" width="${size}" height="${size}" alt="${alt}">`
export function sources(t){
   const tool=id=>`<button type="button" data-tool="${id}" aria-label="${groups[id].map(key=>names[key]).join(', ')}" aria-pressed="false">${mark(id,28)}</button>`
   const rest=ids.slice(6)
   const rows=[]
   while(rest.length){
     const row=rest.splice(-7)
     rows.unshift(`<div class="brand-row">${row.map(tool).join('')}</div>`)
   }
   return `<div class="sources" role="group" aria-label="${t('支持的会话来源','Supported sources')}">
     ${ids.slice(0,6).map(tool).join('')}
     <button type="button" data-catalog aria-controls="brand-field" aria-expanded="false"><span>${t('更多','More')}</span><span>${t('收起','Less')}</span></button>
     <div id="brand-field" inert><div class="brand-sheet"><div class="brand-set">${rows.join('')}</div></div></div>
   </div>`
 }
let pinnedId
export function installSources({host,motion,signal,select}){
   const sources=host.querySelector('.sources')
   const orbit=document.getElementById('orbit')
   const copy=host.querySelector('.hero-copy')
   const field=sources.querySelector('#brand-field')
   const open=sources.querySelector('[data-catalog]')
   const buttons=[...sources.querySelectorAll('[data-tool]')]
   const events={signal}
   const letters=[...copy.querySelectorAll('h1 span')].reverse()
   let active,pinned=buttons.find(button=>button.dataset.tool===pinnedId)||null,wave=[]
   function illuminate(){
     if(copy.inert||document.documentElement.classList.contains('paused'))return
     for(const animation of wave)animation.cancel()
     wave=letters.map((letter,i)=>letter.animate([
       {},{color:'var(--cyan)',offset:.24},{color:'var(--azure)',offset:.5},{}
     ],{duration:780,delay:i*64,easing:'ease-in-out'}))
   }
   function show(button=null){
     for(const el of buttons){
       el.setAttribute('aria-pressed',String(el===pinned))
       el.classList.toggle('preview',el===button)
     }
     pinnedId=pinned?.dataset.tool
     open.classList.toggle('selected',!!pinned&&field.contains(pinned))
     if(active===button)return
     active=button
     select(button?.dataset.tool)
     if(!button){motion?.({logo:null});return}
     const image=button.querySelector('img')
     const present=()=>{
       if(active!==button||!image.naturalWidth)return
       motion?.({logo:image})
       illuminate()
     }
     if(image.complete)present()
     else image.addEventListener('load',present,{once:true,signal})
   }
   const clear=()=>{pinned=null;show()}
   function expand(value){
     if(!value&&field.contains(document.activeElement))open.focus({preventScroll:true})
     open.setAttribute('aria-expanded',value)
     copy.inert=value
     field.inert=!value
     if(!value)show(pinned)
   }
   open.addEventListener('click',()=>expand(field.inert),events)
   orbit.addEventListener('pointerdown',clear,events)
   function dismiss(event){
     if(!field.inert&&!sources.contains(event.target))expand(false)
   }
   document.addEventListener('pointerdown',dismiss,events)
   document.addEventListener('focusin',dismiss,events)
   document.addEventListener('keydown',event=>{
     if(event.key!=='Escape'||event.defaultPrevented||event.target.closest?.('.tape')||document.querySelector('dialog[open]'))return
     if(!field.inert){
       expand(false)
       open.focus({preventScroll:true})
     }else clear()
   },events)
   sources.addEventListener('keydown',event=>{
     const directions=['ArrowUp','ArrowDown','ArrowLeft','ArrowRight']
     if(!directions.includes(event.key)||event.altKey||event.metaKey||event.ctrlKey)return
     if(event.target===open&&event.key==='ArrowUp'&&field.inert)expand(true)
     const rows=field.inert?[]:[...field.querySelectorAll('.brand-row')].map(el=>Array.from(el.children))
     rows.push([...buttons.slice(0,6),open])
     const y=rows.findIndex(row=>row.includes(event.target))
     if(y<0)return
     event.preventDefault()
     const row=rows[y],x=row.indexOf(event.target)
     const next=event.key==='ArrowDown'?1:-1
     const target=rows[(y+next+rows.length)%rows.length]
     const side=event.key==='ArrowRight'?1:-1
     const button=directions.indexOf(event.key)<2?target[Math.floor((x+.5)*target.length/row.length)]:row[(x+side+row.length)%row.length]
     button.focus({preventScroll:true})
   },events)
   for(const button of buttons){
     button.addEventListener('pointerenter',event=>{if(event.pointerType!=='touch')show(button)},events)
     button.addEventListener('pointerleave',event=>{
       if(event.pointerType!=='touch'&&!event.relatedTarget?.closest?.('[data-tool]'))show(pinned)
     },events)
     button.addEventListener('focus',()=>{if(button.matches(':focus-visible'))show(button)},events)
     button.addEventListener('blur',event=>{if(!event.relatedTarget?.closest?.('[data-tool]'))show(pinned)},events)
     button.addEventListener('click',()=>{
       pinned=pinned===button?null:button
       show(pinned)
       if(!field.inert)expand(false)
     },events)
   }
   show(pinned)
   signal.addEventListener('abort',()=>{
     for(const animation of wave)animation.cancel()
     motion?.({logo:null})
   },{once:true})
 }
