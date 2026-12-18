import {lines,recordings,cols} from './session.js'
import {mark,names} from './brands.js'

export const minColumnsWidth=682
const inks={0:'#04161a',2:'#81dfb3',3:'#ffcb77',5:'#d5a4fa',6:'#63ded7',8:'#9aaabe'}
const paper='#0c131b'
const plain='#eef3fa'
const box={'─':'lr','│':'ud','┌':'rd','┐':'ld','└':'ru','┘':'lu'}
const play='<svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M3 1.8v12.4L14 8Z" fill="currentColor"/></svg>'
const pause='<svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M4 2v12M12 2v12" stroke="currentColor" stroke-width="3"/></svg>'
const strip=s=>s.replace(/\x1b\[[\d;]*m/g,'')

export function terminal(t,icon){
 return `<section class="fx-row tape" id="find-matches" aria-label="${t('Recall 终端实录','Recorded Recall terminal')}">
   <div class="strip">
    <div class="session-title">${icon('terminal',18)}<strong>recall</strong><span>v1.2.0</span></div>
    <div class="film">${t('终端实录 · 示例会话','Terminal recording · sample sessions')}</div>
    <span class="pan-hint">${t('示例 · 左右滑动','Demo · Swipe ↔')}</span>
    <button type="button" class="play" data-tape="play"></button>
   </div>
   <div class="timeline" aria-hidden="true"><i></i></div>
   <div class="viewport" tabindex="0" role="group" aria-label="${t('实录回放。上下键切换预览，Enter 打开对话，Esc 返回。','Recorded frames. Use the arrow keys to preview a session, Enter for details and Esc to return.')}">
     <canvas width="1060" height="260" aria-hidden="true"></canvas><pre class="transcript"></pre>
   </div>
   <div class="controls">
     <div class="cue"><span class="performer"></span><span class="subject"></span></div>
     <div class="keys">
      <button data-tape="up" aria-label="${t('上一段对话','Previous session')}"><kbd>↑</kbd></button>
      <button data-tape="down" aria-label="${t('下一段对话','Next session')}"><kbd>↓</kbd></button>
      <button data-tape="detail"></button>
     </div>
   </div>
 </section>`
}

export function draw(canvas,[rows,cx,cy],text=lines){
 const width=canvas.clientWidth
 if(!width)return
 const scale=Math.max(2,Math.min(devicePixelRatio,3))
 const px=width/cols
 const py=Math.round(px*(width>865?1.86:1.98)*scale)/scale
 const height=py*rows.length
 canvas.width=Math.round(width*scale)
 canvas.height=Math.round(height*scale)
 canvas.style.height=height+'px'
 const ctx=canvas.getContext('2d')
 ctx.scale(scale,scale)
 ctx.fillStyle=paper
 ctx.fillRect(0,0,width,height)
 const font=px*1.62
 ctx.font='500 '+font+'px Plex, Menlo, monospace'
 ctx.textBaseline='middle'
 ctx.textAlign='center'
 const round=v=>Math.round(v*scale)/scale
 const lw=Math.max(1,Math.round(px*.105*scale)/scale)
 let fg=plain,bg=null,bold=false
 function stroke(ch,x,y){
  const left=round(x),right=round(x+px),top=round(y),bottom=round(y+py)
  const mx=round(x+(px-lw)/2),my=round(y+(py-lw)/2)
  const arms=box[ch]
  if(arms.includes('l'))ctx.fillRect(left,my,mx+lw-left,lw)
  if(arms.includes('r'))ctx.fillRect(mx,my,right-mx,lw)
  if(arms.includes('u'))ctx.fillRect(mx,top,lw,my+lw-top)
  if(arms.includes('d'))ctx.fillRect(mx,my,lw,bottom-my)
 }
 rows.forEach((index,row)=>{
  let col=0
  const y=row*py
  for(const token of text[index].matchAll(/\x1b\[([\d;]*)m|([^\x1b]+)/gu)){
   if(token[1]!==undefined){
    const [mode,depth,...value]=token[1].split(';').map(Number)
    const color=depth===2?'rgb('+value.join(',')+')':inks[value[0]]
    if(mode===0){fg=plain;bg=null;bold=false}
    if(mode===1)bold=true
    if(mode===38)fg=color
    if(mode===48)bg=color
    if(mode===39)fg=plain
    if(mode===49)bg=null
    continue
   }
   const text=token[2]
   if(bg){
    ctx.fillStyle=bg
    ctx.fillRect(round(col*px),y,round((col+text.length)*px)-round(col*px),py)
   }
   ctx.fillStyle=fg
   for(const ch of text){
    const x=col++*px
    if(ch===' ')continue
    if(box[ch])stroke(ch,x,y)
    else if('▁▂▃▄▅▆▇█'.includes(ch)){
     const h=(ch.codePointAt(0)-0x2580)/8
     ctx.fillRect(round(x),round(y+py*(1-h)),round(x+px)-round(x),round(y+py)-round(y+py*(1-h)))
    }else{
     ctx.fillText(ch,x+px/2,y+py*.52)
     if(bold)ctx.fillText(ch,x+px/2+.35,y+py*.52)
    }
   }
  }
 })
 if(cx>=0){
  ctx.fillStyle=inks[6]
  ctx.fillRect(round(cx*px),cy*py+1,Math.max(1.5,px*.21),py-2)
 }
 canvas.nextElementSibling.textContent=rows.map(i=>strip(text[i])).join('\n')
}

const subjects={
 'Thumbnail downloads':'缩略图下载','Duplicate uploads':'重复上传','Preview cache':'缩略图缓存','Build cache':'构建缓存',
 'Missing deep links':'失效的深链接','Back button':'浏览器后退','Midnight builds':'午夜构建','Shifted dates':'日期偏移',
 'Sidebar width':'侧栏宽度','Keyboard focus':'键盘焦点','Flaky snapshot':'偶尔失败的快照测试','Parallel tests':'并行测试',
 'Missing rows':'分页漏掉的记录','Page order':'分页顺序','Reader position':'上次读到的位置','Jump to result':'跳转到搜索结果',
 'First launch':'首次启动','Renamed files':'文件改名','Large downloads':'大文件下载','Column order':'导出列顺序',
 'Slow builds':'构建超时','Missing progress':'进度条没动','Missing glyphs':'缺失的字符','Layout shift':'布局偏移'
}
const reduced=matchMedia('(prefers-reduced-motion: reduce)')
let paused=reduced.matches
let saved
export function bindTerminal(el,t,signal){
 const canvas=el.querySelector('canvas')
 const viewport=el.querySelector('.viewport')
 const who=el.querySelector('.performer')
 const topic=el.querySelector('.subject')
 const timeline=el.querySelector('.timeline i')
 const btn=key=>el.querySelector('[data-tape="'+key+'"]')
 let source,word,titles,frames,end,frame,timer,progress
 let durations,total
 let visible=false,held=false
 const events={signal}
 function render(){
   el.toggleAttribute('data-pan',viewport.clientWidth<minColumnsWidth)
   el.dataset.frame=frame
   draw(canvas,frames[frame])
 }
 function stop(){
   clearTimeout(timer)
   progress?.cancel()
 }
 function schedule(){
   stop()
   if(!visible||document.hidden||paused||held||signal.aborted)return
   const delay=durations[frame]
   if(!reduced.matches){
     const elapsed=durations.slice(0,frame).reduce((a,b)=>a+b,0)
     const before=elapsed/total,after=(elapsed+delay)/total
     progress=timeline.animate([{transform:'scaleX('+before+')'},{transform:'scaleX('+after+')'}],{duration:delay,fill:'forwards'})
   }
   timer=setTimeout(()=>{
     frame=frame>=end+3?0:frame+1
     if(frame===end+2||frame===0)viewport.scrollLeft=0
     paint()
   },delay)
 }
 function paint(){
   render()
   const detail=frame===end+2||frame===end+4
   const first=frame===end||frame===end+4
   const typing=frame<end
   const agent=source==='all'?(first?'claude':'codex'):source
   const title=titles[first?0:1]
   if(who.dataset.agent!==agent){
     who.dataset.agent=agent
     who.innerHTML=mark(agent,16)+'<b>'+names[agent]+'</b>'
   }
   topic.textContent=typing?t('搜索 ','Search ')+word:detail?t('对话原文','Full conversation'):t(subjects[title],title)
   const playing=!paused&&!held
   el.dataset.playing=playing
   el.dataset.phase=typing?'input':detail?'detail':first?'first':'second'
   btn('play').innerHTML=playing?pause+t('暂停','Pause'):play+t('继续','Play')
   btn('up').disabled=detail||first||typing
   btn('down').disabled=detail||!first
   btn('detail').disabled=typing
   btn('detail').innerHTML=detail?'<kbd>Esc</kbd>'+t('返回','Back'):'<kbd>Enter</kbd>'+t('原文','Details')
   schedule()
 }
 function select(id='all'){
   if(id===source||signal.aborted)return
   source=id
   el.dataset.source=id
   const record=recordings[id]
   word=record[0]
   titles=record[1]
   frames=record[2]
   end=word.length
   durations=[780,...Array(end-1).fill(124),1550,2800,3020,1550]
   total=durations.reduce((a,b)=>a+b,0)
   held=false
   frame=paused?end+1:0
   if(saved?.source===id){
     frame=saved.frame
     held=saved.held
   }
   saved=null
   viewport.scrollLeft=0
   paint()
 }
 function act(action){
   if(action==='play'){
     paused=!paused&&!held
     held=false
     if(frame===end+4&&!paused)frame=end
     paint()
     return
   }
   if(btn(action).disabled)return
   held=true
   if(action==='detail')viewport.scrollLeft=0
   frame=action==='up'?end:action==='down'?end+1:frame===end+2?end+1:frame===end+4?end:frame===end?end+4:end+2
   paint()
   viewport.focus({preventScroll:true})
 }
 el.addEventListener('click',event=>{
   const target=event.target.closest('[data-tape]')
   if(target)act(target.dataset.tape)
 },events)
 viewport.addEventListener('keydown',e=>{
   if(e.ctrlKey||e.altKey||e.metaKey||e.isComposing)return
   const detail=frame===end+2||frame===end+4
   const action={ArrowUp:'up',ArrowDown:'down',Enter:detail?null:'detail',Escape:detail?'detail':null,' ':'play'}[e.key]
   if(!action)return
   e.preventDefault()
   act(action)
 },events)
 canvas.addEventListener('click',e=>{
   if(frame!==end&&frame!==end+1&&frame!==end+3)return
   const r=canvas.getBoundingClientRect()
   if(e.clientX-r.left>r.width*.45)return
   const row=Math.floor((e.clientY-r.top)/r.height*frames[frame][0].length)
   if(row===5||row===6)act(row===5?'up':'down')
 },events)
 const observer=new ResizeObserver(render)
 const watch=new IntersectionObserver(([entry])=>{
   visible=entry.isIntersecting
   schedule()
 },{threshold:0})
 observer.observe(viewport)
 watch.observe(viewport)
 document.addEventListener('visibilitychange',schedule,events)
 reduced.addEventListener('change',()=>{
   paused=reduced.matches
   if(paused&&frame<end)frame=end+1
   paint()
 },events)
 document.fonts.load('500 16px Plex').then(()=>{if(!signal.aborted)render()})
 signal.addEventListener('abort',()=>{
   saved={source,frame,held}
   stop()
   observer.disconnect()
   watch.disconnect()
 },{once:true})
 return select
}
