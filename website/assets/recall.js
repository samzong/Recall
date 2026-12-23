import {features,bindFeatures,destination} from './features.js'
import {mark,sources,installSources} from './brands.js'
import {hasPosts,journal} from './journal.js'
import {renderGuide,smallDocs,toggleTree} from './guide.js'
import {ring} from './orbit.js'
const $=selector=>document.querySelector(selector)
const root=document.documentElement
const dialog=$('dialog')
let query=new URLSearchParams(location.search)
const current=()=>location.hash.slice(1).split('/')
const esc=text=>text.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;')
const storage={
  get(name){try{return localStorage.getItem('echo-'+name)}catch{return null}},
  set(name,value){try{localStorage.setItem('echo-'+name,value)}catch{}}
}
let en=(query.get('lang')||storage.get('lang'))==='en'
let dark=(query.get('theme')||storage.get('theme')||'dark')==='dark'
const reduced=matchMedia('(prefers-reduced-motion: reduce)')
let playing=!reduced.matches
let view=''
let activeURL=''
let navWatcher
let motion
let request=0
const t=(zh,english)=>en?english:zh
const glyphs={
  arrow:'M3 12h17m-7-7 7 7-7 7',external:'M6 18 18 6M6 6h12v12',back:'M21 12H4m7-7-7 7 7 7',
  moon:'M21 13a9 9 0 0 1-10-10 9 9 0 1 0 10 10Z',
  sun:'M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5',
  globe:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM3 12h18M12 3c-5 4.6-5 13.4 0 18 5-4.6 5-13.4 0-18Z',
  copy:'M9 9h12v12H9zM15 6V3H3v12h3',
  search:'M16.5 16.5 21 21M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0Z',
  done:'M4 12l5 5L20 6',close:'M5 5l14 14M5 19 19 5',menu:'M3 8h18M3 16h18',
  docs:'M12 5Q7 2 2 4v15q5-2 10 1 5-3 10-1V4q-5-2-10 1v15',
  install:'M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5',
  usage:'M3 3v18h18M8 15v-4m5 4V5m5 10V8',
  sync:'M3 10 7 6h13m-4-4 4 4-4 4M21 14l-4 4H4m4-4-4 4 4 4',
  package:'m3 7 9-5 9 5v10l-9 5-9-5Zm0 0 9 5 9-5m-9 5v10M7.5 4.5l9 5',
  connect:'M9 14a5 5 0 0 0 7 0l4-4a5 5 0 0 0-7-7l-2 2m4 5a5 5 0 0 0-7 0l-4 4a5 5 0 0 0 7 7l2-2',
  down:'m6 9 6 6 6-6',terminal:'m4 6 6 6-6 6m9 0h7'
}
const icon=(id,s=18)=>`<svg width="${s}" height="${s}" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="${glyphs[id]}"/></svg>`
const button=(action,inner,label='',className='')=>`<button class="${className}" data-act="${action}" ${label?'aria-label="'+label+'" title="'+label+'"':''}>${inner}</button>`
const repo='https://github.com/recall-org/Recall'
const external=(url,title)=>`<a href="${url}" target="_blank" rel="noreferrer">${title}${icon('external',14)}</a>`
const commands=new Map([
 ['recall','install'],
 ['recall search','search'],
 ['recall session list','session-list'],
 ['recall session list --local-only','session-list'],
 ['recall session resume','session-resume'],
 ['recall session handoff','session-handoff'],
 ['recall usage','usage'],
 ['file_history','file-history'],
 ['recall remote sync','remote-sync'],
 ['recall session share','session-share'],
 ['recall session retract','session-retract'],
 ['recall ext','extensions'],
 ['recall recap','recap'],
 ['recall probe','probe'],
 ['recall services','services'],
 ['recall export','export'],
 ['recall export wait','export-wait'],
 ['recall export --changes','export-changes']
])
const book=[...new Set(commands.values())]
const commandLinks=()=>[...document.querySelectorAll('article .command-link')]
const chapter=()=>book.indexOf(view)
const isHome=()=>view==='home-1'
const link=(to,inner,cls='')=>`<a href="#${to}" class="${cls}" ${view===to?'aria-current="page"':''}>${inner}</a>`
const productLinks=(prefix='')=>link('home-1/features',prefix+t('功能','Features'))+link('install',prefix+t('使用指南','Guide'))+(hasPosts?link('blogs',prefix+t('博客','Blogs')):'')
function footer(home){
 return `<div class="foot-top" id="footer">
   ${home}
   <div>${external(repo+'/releases',t('版本记录','Releases'))}${external(repo+'/issues',t('反馈问题','Issues'))}</div>
 </div>`
}
function navbar(){
  const rail=chapter()>=0&&$('.doc-rail')&&!$('#reader').inert?`<button data-act="doc-tree" class="rail-trigger" aria-label="${t('本页目录','On this page')}" aria-expanded="${!!$('.doc-rail.expanded')}" aria-controls="doc-tree">${icon('docs',17)}<span>${t('目录','Contents')}</span>${icon('down',13)}</button>`:''
  const home=link('home-1','<img src="./assets/recall.svg" width="37" height="37" alt="">Recall','logo')
  const language=button('lang',icon('globe')+t('EN','ZH'),t('切换到英文','Switch to Chinese (ZH)'),'language')
  const palette=button('theme',icon(dark?'sun':'moon',20),dark?t('切换到浅色','Switch to light mode'):t('切换到深色','Switch to dark mode'),'theme')
  const github=`<a href="${repo}" target="_blank" rel="noreferrer" aria-label="GitHub" title="GitHub">${mark('github',23)}</a>`
  const navigation='<nav>'+productLinks('<span aria-hidden="true">/</span>')+'</nav>'
  const menu=button('menu',icon('menu',22),t('打开导航','Open menu'),'hamburger')
  $('header').innerHTML=`<div class="wrap bar">${home}${rail}${navigation}<div class="settings">${language}${palette}${github}${menu}</div></div>`
  if(chapter()>0)$('header nav a[href="#install"]').setAttribute('aria-current','location')
  $('.foot').innerHTML=footer(home)
}
function wordmark(){
 const shapes=[
  ['11111110','11111111','11000011','11000011','11111110','11111000','11011100','11001110','11000111'],
  ['0000000','0000000','0111110','1100011','1111111','1111111','1100000','1110011','0111110'],
  ['0000000','0000000','0111110','1110111','1100000','1100000','1100000','1110111','0111110'],
  ['0000000','0000000','0111110','0000111','0111111','1110011','1100011','1100111','0111011'],
  ['1110','1110','0110','0110','0110','0110','0110','0111','0011'],
  ['1110','1110','0110','0110','0110','0110','0110','0111','0011']
 ]
 return shapes.map((rows,i)=>{
  const path=rows.map((row,y)=>[...row.matchAll(/1+/g)].map(m=>`M${m.index} ${y}h${m[0].length}v1H${m.index}Z`).join('')).join('')
  return `<span style="--i:${i};width:${rows[0].length}em"><svg viewBox="0 0 ${rows[0].length} 9" aria-hidden="true" fill="currentColor"><path d="${path}"/></svg></span>`
 }).join('')
}
function hero(select){
  const letters=wordmark()
  const line=t('在终端搜索 AI 编程对话','Search your AI coding sessions')
  const body=t('用文件名或报错，在本机找回 Claude&nbsp;Code、Codex 等工具里聊过的原话。离线也能搜。','Use a filename or error message to find past chats in Claude&nbsp;Code, Codex and other tools. Search offline from your terminal.')
  $('#intro').innerHTML=`<div class="lead">
   <div class="hero-copy"><h1 aria-label="Recall">${letters}<i aria-hidden="true"></i></h1><h2>${line}</h2><p>${body}</p>
    <div class="actions">${command('brew install samzong/tap/recall')}${link('install',t('安装指南','Install guide')+icon('arrow',16),'secondary')}</div>
    <div class="launch">${t('安装后运行 <code>recall</code><span>，输入关键词开始搜索。</span>','Run <code>recall</code><span> after installation and type a search term.</span>')}</div>
   </div>${sources(t)}</div>`
  installSources({host:$('#intro'),motion,signal:navWatcher.signal,select})
}
const files={}
async function read(file){
 if(files[file])return files[file]
 const res=await fetch('./assets/'+file)
 if(!res.ok)throw Error(file)
 return files[file]=await res.text()
}
const inline=s=>esc(s).replace(/\[([^\]]+)\]\((https:\/\/github\.com\/[a-zA-Z0-9-]+(?:\/[\w./#\u4e00-\u9fff-]*)?)\)|`([^`]+)`|(Ctrl\+[FPR]|Enter|Esc|↑|↓)/g,(_,label,url,code,key)=>{
 if(url)return external(url,label)
 if(code==='c')return '<kbd>c</kbd>'
 if(code){
   const page=commands.get(code)
   const html='<code>'+code+'</code>'
   return page&&page!==view?link(page,html,'command-link'):html
 }
 return '<kbd>'+key+'</kbd>'
})
function command(raw){
 const pretty=esc(raw).replace(/(--[\w-]+)/g,'<b>$1</b>').replace(/^(recall|brew)(?= |$)/gm,'<strong>$1</strong>')
 return `<div class="command"><pre><span class="prompt" aria-hidden="true">$</span><code>${pretty}</code></pre>${button('copy',icon('copy',17),t('复制命令','Copy command'))}</div>`
}
function markdown(text){
 return text.trim().split(/\n\s*\n/).map(block=>{
  if(block.startsWith('```')){
    const cmd=block.split('\n').slice(1,-1).join('\n')
    return command(cmd)
  }
  if(block.startsWith('| ')){
    const [head,rule,...rows]=block.split('\n')
    const row=(s,tag)=>'<tr>'+s.trim().slice(1,-1).split('|').map(cell=>'<'+tag+'>'+inline(cell.trim())+'</'+tag+'>').join('')+'</tr>'
    if(/^\|[ |:-]+\|$/.test(rule))return '<table><thead>'+row(head,'th')+'</thead><tbody>'+rows.map(s=>row(s,'td')).join('')+'</tbody></table>'
  }
  if(block.startsWith('> '))return '<blockquote>'+inline(block.slice(2))+'</blockquote>'
  if(block.startsWith('## '))return '<h2>'+inline(block.slice(3))+'</h2>'
  return '<p>'+inline(block)+'</p>'
 }).join('')
}
function split(raw){
 const [heading,...parts]=raw.trim().split(/^## /m)
 const [title,...text]=heading.trim().split('\n')
 return {title:title.replace(/^# /,''),lead:text.join('\n').trim(),parts:parts.map(p=>{const [label,...body]=p.split('\n');return {label,body:body.join('\n').trim()}})}
}
let inFrame=true
function setMotion(){
 motion?.({play:playing,visible:isHome()&&inFrame,dark})
 root.classList.toggle('paused',!playing)
 $('#stage').classList.toggle('in-frame',inFrame)
}
function refreshUI(){
 root.lang=en?'en':'zh-CN'
 root.dataset.theme=dark?'dark':'light'
 navbar()
 setMotion()
}
async function route(translate=false,restore){
 const [next,segment,layout]=current()
 const available=book.includes(next)||next==='home-1'||hasPosts&&next==='blogs'
 const routeName=available?next:next==='docs'?'install':'home-1'
 const part=available?segment:undefined
 if(next&&!available)history.replaceState(null,'','#'+routeName)
 activeURL=location.href
 const token=++request
 const last=view
 view=routeName
 const scroll=window.scrollY
 const topEdge=$('header').getBoundingClientRect().bottom
 const section=translate&&[...document.querySelectorAll('article section,.fx-row,.foot-top')].find(el=>el.getBoundingClientRect().bottom>topEdge+6)?.id
 const sectionTop=section&&document.getElementById(section).getBoundingClientRect().top
 if(dialog.open)dialog.close()
 if($('.doc-rail.expanded'))toggleTree(false)
 navWatcher?.abort()
 navWatcher=new AbortController()
 let activateGuide,activateJournal
 if(chapter()>=0)root.dataset.layout='D1'
 else delete root.dataset.layout
 $('#reader').inert=!isHome()
 $('#stage').hidden=!isHome()
 $('#reader').hidden=isHome()
 $('.foot').hidden=false
 const featurePanel=$('#features')
 featurePanel.hidden=view!=='home-1'
 featurePanel.innerHTML=featurePanel.hidden?'':features(t,icon,command)
 document.title=t('Recall · 在本机搜索 AI 编程会话','Recall · Local search for AI coding sessions')
 refreshUI()
 if(isHome()){
   const select=bindFeatures(featurePanel,navWatcher.signal,t,key=>{
     history.replaceState(null,'','#home-1/'+key)
     activeURL=location.href
   })
   hero(select)
   $('#reader').innerHTML=''
 }else{
   try{
     $('#intro').innerHTML=''
     const suffix=en?'en':'zh'
     if(chapter()>=0){
       const guides=await Promise.all(['guide','guide-extensions'].map(name=>read(name+'.'+suffix+'.md')))
       if(token!==request)return
       const pages=guides.flatMap(text=>text.trim().split(/^# /m).filter(Boolean).map(split))
       activateGuide=renderGuide({book,commands,view,pages,t,esc,link,icon,inline,markdown,signal:navWatcher.signal})
     }else{
       const page=await journal({part,layout,language:suffix,t,read,split,esc,inline,markdown,link,icon})
       if(token!==request)return
       $('#reader').innerHTML=page.html
       document.title=page.title+' · Recall'
       activateJournal=page.bind
     }
     $('#reader').inert=false
     if(activateGuide)navbar()
   }catch{
     if(token!==request)return
     $('#reader').inert=false
     const guide=chapter()>=0
     const message=guide?t('快速开始指南加载失败。','Could not load the quick start guide.'):t('博客加载失败。','Could not load the blog.')
     const fallback=guide?external(repo+t('/blob/main/README.zh-CN.md',''),t('在 GitHub 查看说明','Read the guide on GitHub')):''
     $('#reader').innerHTML='<div class="failed" role="alert"><p>'+message+'</p>'+button('retry',t('重试','Retry'))+fallback+'</div>'
   }
 }
 if(token!==request)return
 const sectionId=view==='blogs'?layout:part
 const anchor=view==='home-1'?destination(part):/^[1-9]\d*$/.test(sectionId)?$('#part-'+sectionId):null
 const same=section&&document.getElementById(section)
 const origin=restore?.command&&commandLinks()[restore.index]
 if(origin&&origin.hash===restore.command){
   await new Promise(requestAnimationFrame)
   if(token!==request)return
   origin.scrollIntoView({block:'center',behavior:'instant'})
   origin.focus({preventScroll:true})
 }else if(translate&&scroll>0&&same&&sectionTop<innerHeight*.5)window.scrollBy(0,same.getBoundingClientRect().top-sectionTop)
 else if(translate)window.scrollTo(0,scroll)
 else if(anchor)anchor.scrollIntoView({block:'start',behavior:view==='home-1'&&last===view&&playing?'smooth':'instant'})
 else window.scrollTo(0,0)
 activateGuide?.()
 activateJournal?.(navWatcher.signal)
}
function showMenu(){
 const label=t('导航','Navigation')
 const close=button('close',icon('close'),t('关闭','Close'))
 dialog.ariaLabel=label
 dialog.innerHTML=`<div class="dialog-bar"><b>${label}</b>${close}</div><nav>${productLinks()+external(repo,mark('github',20)+'GitHub')}</nav>`
 dialog.showModal()
 dialog.scrollTop=0
}
function copyFeedback(btn){
 btn.innerHTML=icon('done',17)
 $('#notice').textContent=t('已复制','Copied')
 setTimeout(()=>{btn.innerHTML=icon('copy',17);$('#notice').textContent=''},1600)
}
async function copy(btn){
 const code=btn.previousElementSibling.querySelector('code')
 try{await navigator.clipboard.writeText(code.textContent);copyFeedback(btn)}
 catch{
   const r=document.createRange()
   r.selectNodeContents(code)
   const selection=getSelection()
   selection.removeAllRanges()
   selection.addRange(r)
   $('#notice').textContent=t('已选中命令，请手动复制','Command selected. Copy it manually.')
   setTimeout(()=>$('#notice').textContent='',3500)
 }
}
function prefer(key,value){
 storage.set(key,value)
 const url=new URL(location.href)
 if(url.searchParams.has(key)){
   url.searchParams.delete(key)
   history.replaceState(null,'',url)
   query=url.searchParams
   activeURL=location.href
 }
}
function setTheme(){
 dark=!dark
 prefer('theme',dark?'dark':'light')
 refreshUI()

 $('.theme').focus({preventScroll:true})
}
document.addEventListener('click',event=>{
 const anchor=event.target.closest('a')
 if(anchor?.classList.contains('command-link')&&!event.metaKey&&!event.ctrlKey&&!event.shiftKey&&!event.altKey)history.replaceState({command:anchor.hash,index:commandLinks().indexOf(anchor)},'')
 if(anchor&&dialog.open)dialog.close()
 if(event.target===dialog){
   const r=dialog.getBoundingClientRect()
   if(event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom)dialog.close()
 }
 if(anchor?.hash&&anchor.origin===location.origin&&anchor.pathname===location.pathname&&anchor.hash===location.hash){
   event.preventDefault()
   if(!jumpToPart())route()
 }
 const btn=event.target.closest('[data-act]')
 if(!btn)return
 const name=btn.dataset.act
 if(name==='theme'){
   if(document.startViewTransition&&!reduced.matches&&playing){
     const r=btn.getBoundingClientRect()
     root.style.setProperty('--ox',r.left+r.width/2+'px')
     root.style.setProperty('--oy',r.top+r.height/2+'px')
     root.classList.add('changing')
     document.startViewTransition(setTheme).finished.finally(()=>root.classList.remove('changing'))
   }else setTheme()
 }
 if(name==='lang'){
   en=!en
   prefer('lang',en?'en':'zh')
   route(true).then(()=>$('.language').focus({preventScroll:true}))
 }
 if(name==='copy')copy(btn)
 if(name==='close')dialog.close()
 if(name==='retry')route()
 if(name==='menu')showMenu()
 if(name==='doc-tree'){
   const open=btn.getAttribute('aria-expanded')!=='true'
   toggleTree(open,!open)
 }
})
document.addEventListener('keydown',e=>{
 if(e.isComposing||e.keyCode===229||dialog.open)return
 if($('.doc-rail')){
   const field=$('.guide-search input')
   if(e.key==='Escape'){
     if($('.doc-rail.expanded'))toggleTree(false,true)
     else if(e.target===field)field.blur()
   }
   if(!field)return
   if((e.key==='/'&&e.target!==field)||((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k')){
     e.preventDefault()
     if(smallDocs.matches&&!$('.doc-rail.expanded'))toggleTree(true)
     field.focus({preventScroll:true})
     field.select()
   }
 }
})
reduced.addEventListener('change',()=>{playing=!reduced.matches;setMotion()})
function jumpToPart(){
 const [name,id,section]=current()
 if(name!==view||name==='blogs'&&id!==$('.edition')?.dataset.post)return false
 const part=name==='blogs'?section:id
 const el=name==='home-1'?destination(part):/^[1-9]\d*$/.test(part)?$('#part-'+part):null
 if(!el)return false
 if(dialog.open)dialog.close()
 el.scrollIntoView({block:'start',behavior:playing?'smooth':'instant'})
 return true
}
function navigate(event){
 if(activeURL===location.href)return
 const currentQuery=new URLSearchParams(location.search)
 if(currentQuery.toString()===query.toString()&&jumpToPart()){
   activeURL=location.href
   return
 }
 if(currentQuery.toString()!==query.toString()){
   query=currentQuery
   en=(query.get('lang')||storage.get('lang'))==='en'
   dark=(query.get('theme')||storage.get('theme')||'dark')==='dark'
 }
 route(false,event.state)
}
window.addEventListener('popstate',navigate)
window.addEventListener('hashchange',navigate)
new IntersectionObserver(([entry])=>{
 inFrame=entry.isIntersecting
 setMotion()
}).observe($('#orbit'))
const orbit=$('#orbit')
try{motion=ring(orbit,playing)}catch(e){console.warn('Particle rendering unavailable',e)}
if(!motion)orbit.classList.add('still')
route()
