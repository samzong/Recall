import {cover} from './covers.js'

const topics={
 design:['产品设计','Product'],
 engineering:['工程实践','Engineering'],
 privacy:['数据与隐私','Data & privacy']
}
const posts=[
  {
    "id": "recall-intelligence",
    "topic": "design",
    "cover": "forget"
  },
  {
    "id": "why-recall",
    "topic": "design",
    "cover": "handoff"
  },
  {
    "id": "recall-team",
    "topic": "privacy",
    "cover": "tokens"
  },
  {
    "id": "recall-extensions",
    "topic": "engineering",
    "cover": "changes"
  }
]
export const hasPosts=posts.length>0
const fileFor=(id,language)=>`posts/${id}.${language}.md`
let archive='blogs'
let selection=''
let filter=''

const two=n=>String(n).padStart(2,'0')
function bindReading(signal){
 const rail=document.querySelector('.post-index')
 const links=[...rail.querySelectorAll('a')]
 const parts=[...document.querySelectorAll('.article-body section')]
 const label=rail.querySelector('output')
 const options={signal}
 let previous
 function mark(){
   const bottom=scrollY+innerHeight>=document.documentElement.scrollHeight-2
   const active=bottom?parts.length-1:Math.max(0,parts.findLastIndex(el=>el.getBoundingClientRect().top<=innerHeight*.24))
   if(previous===active)return
   previous=active
   links.forEach((a,i)=>{
     if(i===active)a.setAttribute('aria-current','location')
     else a.removeAttribute('aria-current')
   })
   label.textContent=two(active+1)+' / '+two(parts.length)
   if(rail.scrollHeight>rail.clientHeight&&links[active]?.offsetHeight){
     const row=links[active]
     if(row.offsetTop<rail.scrollTop)rail.scrollTop=row.offsetTop
     else if(row.offsetTop+row.offsetHeight>rail.scrollTop+rail.clientHeight)rail.scrollTop=row.offsetTop+row.offsetHeight-rail.clientHeight
   }
 }
 rail.querySelector('button').addEventListener('click',e=>{
   const button=e.currentTarget
   button.setAttribute('aria-expanded',String(button.getAttribute('aria-expanded')!=='true'))
 },options)
 rail.addEventListener('click',e=>{
   if(e.target.closest('a')&&!e.metaKey&&!e.ctrlKey&&!e.shiftKey)rail.querySelector('button').setAttribute('aria-expanded','false')
 },options)
 window.addEventListener('scroll',mark,{signal,passive:true})
 window.addEventListener('resize',mark,options)
 document.addEventListener('keydown',event=>{
   if(event.key!=='Escape'||event.defaultPrevented||event.isComposing||document.querySelector('dialog[open]'))return
   const menu=rail.querySelector('button[aria-expanded=true]')
   if(menu){menu.click();menu.focus()}
   else document.querySelector('.article-links a').click()
 },options)
 mark()
}

function bindArchive(collection,signal){
 const root=document.querySelector('.archive')
 const field=root.querySelector('input')
 const rows=[...root.querySelectorAll('.story')]
 const previews=[...root.querySelectorAll('.story-preview')]
 const count=root.querySelector('output')
 const empty=root.querySelector('.no-stories')
 const options={signal}
 const items=()=>rows.filter(a=>!a.hidden)
 const text=collection.map(p=>[p.title,p.lead,...p.parts.map(s=>s.label+' '+s.body)].join(' ').toLowerCase())
 let active
 function choose(row){
   if(row===active)return
   active=row
   if(row)selection=row.dataset.post
   for(const a of rows){
     if(a===row)a.setAttribute('aria-current','true')
     else a.removeAttribute('aria-current')
   }
   previews.forEach((el,i)=>el.hidden=rows[i]!==row)
 }
 function search(){
   filter=field.value
   const q=filter.trim().toLowerCase()
   rows.forEach((a,i)=>a.hidden=!text[i].includes(q))
   const visible=items()
   count.textContent=visible.length+'/'+rows.length
   empty.hidden=!!visible.length
   root.classList.toggle('empty',!visible.length)
   choose(visible.find(a=>a.dataset.post===selection)||visible[0])
 }
 field.value=filter
 field.addEventListener('input',search,options)
 search()
 for(const row of rows){
   row.addEventListener('pointermove',e=>{if(e.pointerType==='mouse')choose(row)},options)
   row.addEventListener('focus',()=>choose(row),options)
   row.addEventListener('click',()=>choose(row),options)
 }
 document.addEventListener('keydown',e=>{
   if(e.isComposing||e.altKey||e.ctrlKey||e.metaKey||e.defaultPrevented||document.querySelector('dialog[open]'))return
   if(e.key==='/'&&e.target!==field){
     e.preventDefault()
     field.focus()
     field.select()
     return
   }
   if(e.key==='Escape'&&e.target===field){
     e.preventDefault()
     field.value=''
     search()
     active?.focus()
     return
   }
   const onPage=e.target===document.body||e.target===field
   if(!active||(!onPage&&!rows.includes(e.target)))return
   if(e.key==='Enter'&&e.target!==active){e.preventDefault();active.click();return}
   const horizontal=e.target!==field&&root.classList.contains('gallery')&&['ArrowLeft','ArrowRight'].includes(e.key)
   if(!horizontal&&e.key!=='ArrowUp'&&e.key!=='ArrowDown')return
   e.preventDefault()
   const list=items()
   const offset=e.key==='ArrowUp'||e.key==='ArrowLeft'?-1:1
   const next=list[(list.indexOf(active)+list.length+offset)%list.length]
   choose(next)
   if(!onPage)next.focus({preventScroll:true})
   next.scrollIntoView({block:'nearest'})
 },options)
}

function layoutIcon(isGallery){
 const path=isGallery?'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z':'M3 5h3m4 0h11M3 12h3m4 0h11M3 19h3m4 0h11'
 return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><path d="${path}"/></svg>`
}
function teamArchitecture(t){
 const channel=(symbol,title,subtitle,label)=>`<div class="channel"><div class="endpoint"><strong>${title}</strong><span>${subtitle}</span></div><div class="flow"><b aria-hidden="true">${symbol}</b>${label}</div></div>`
 return `<figure class="team-map">
  <figcaption>${t('Recall Team · 压测架构','Recall Team · Test setup')}</figcaption>
  ${channel('↓',t('我的电脑','My computer'),t('本机索引 → Team 客户端','Local index → Team client'),t('同步选定项目','Sync selected projects'))}
  ${channel('↕',t('你的电脑','Your computer'),t('搜索 → Team 客户端','Recall search → Team client'),t('发送查询，取回结果','Send query, get results'))}
  <div class="gateway">Nginx · ${t('分发请求','Load balancer')}</div>
  <div class="branch" aria-hidden="true"></div>
  <div class="replica">${t('Team 实例 A','Team replica A')}</div>
  <div class="replica">${t('Team 实例 B','Team replica B')}</div>
  <div class="branch reverse" aria-hidden="true"></div>
  <div class="database"><strong>PostgreSQL</strong><span>${t('共享数据库 · 会话内容与搜索索引','Shared database · Sessions and search index')}</span></div>
 </figure>`
}


async function journal({part,layout,language,t,read,split,esc,inline,markdown,link,icon}){
 const current=posts.find(p=>p.id===part)
 const category=posts.some(p=>p.topic===part)?part:''
 const topic=p=>t(...topics[p.topic])
 const name=t('博客','Blogs')
 const path=post=>'blogs/'+post.id
 const file=p=>fileFor(p.id,language).slice(6)
 const load=async post=>({...post,...split(await read(fileFor(post.id,language)))})
 const meta=p=>`<span class="post-meta"><span>${topic(p)}</span><span>${t(p.parts.length+' 节',p.parts.length+' sections')}</span></span>`
 if(current){
   const p=await load(current)
   const index=posts.indexOf(current)
   const following=posts.slice(index+1).concat(posts.slice(0,index))
   const related=await Promise.all([following.find(q=>q.topic===current.topic),following.find(q=>q.topic!==current.topic)].filter(Boolean).map(load))
   const body=text=>text.split(/^```team-architecture\n([\s\S]*?)\n```$/m).map((part,i)=>i%2?teamArchitecture(t):markdown(part)).join('')
   const chapters=p.parts.map((s,i)=>`<section id="part-${i+1}"><h2><span aria-hidden="true">${two(i+1)}</span>${esc(s.label)}</h2>${body(s.body)}</section>`).join('')
   const toc=p.parts.map((s,i)=>link(path(p)+'/'+(i+1),`<span>${two(i+1)}</span>${esc(s.label)}`)).join('')
   const contents=t('目录','Contents')
   const html=`<article class="edition" data-post="${p.id}">
     <div class="article-links">
       ${link(archive,icon('back',16)+name+'<kbd>Esc</kbd>')}
       <span class="filepath">${file(p)}</span>
       ${link('blogs/'+p.topic,topic(p),'topic')}
     </div>
     <aside class="post-index">
       ${cover(p.cover)}
       <div class="index-label">
         <span>${contents}</span>
         <button aria-expanded="false" aria-controls="chapter-list">${contents}${icon('down',16)}</button>
         <output>01 / ${two(p.parts.length)}</output>
       </div>
       <nav id="chapter-list" aria-label="${contents}">${toc}</nav>
     </aside>
     <div class="article-body">
       <div class="story-head"><h1>${esc(p.title)}</h1><p>${inline(p.lead)}</p></div>
       ${chapters}
       ${p.source?`<div class="references"><a href="${esc(p.source)}" target="_blank" rel="noreferrer">${icon('connect',16)}${t('原始资料','Source')}${icon('external',14)}</a></div>`:''}
       ${related.length?`<div class="continue">
         <div class="read-on"><h2>${t('接着读','Keep reading')}</h2>${link('blogs',t('所有文章','All posts')+icon('arrow',16))}</div>
         ${related.map(q=>link(path(q),`${cover(q.cover)}<div>${meta(q)}<h3>${esc(q.title)}</h3></div>${icon('arrow',18)}`,'related')).join('')}
       </div>`:''}
     </div>
   </article>`
   return {html,title:p.title,bind:signal=>{selection=p.id;bindReading(signal)}}
 }
 const selections=[['',t('全部','All')],...Object.entries(topics).filter(([id])=>posts.some(p=>p.topic===id)).map(([id,pair])=>[id,t(...pair)])]
 const gallery=part==='grid'||layout==='grid'
 const target=(id,grid)=>['blogs',id,grid?'grid':''].filter(Boolean).join('/')
 const tabs=selections.map(([id,label])=>`<a href="#${target(id,gallery)}" ${id===category?'aria-current="page"':''}>${label}</a>`).join('')
 const modes=[false,true].map(mode=>{
   const label=mode?t('封面网格','Grid view'):t('列表与预览','List and preview')
   return `<a href="#${target(category,mode)}" title="${label}" aria-label="${label}" ${mode===gallery?'aria-current="page"':''}>${layoutIcon(mode)}</a>`
 }).join('')
 const collection=await Promise.all(posts.filter(p=>!category||p.topic===category).map(load))
 const row=p=>`<a href="#${path(p)}" class="story" data-post="${p.id}">
   ${gallery?cover(p.cover):'<span class="pointer" aria-hidden="true">❯</span>'}
   <div class="summary"><h2>${esc(p.title)}</h2>${meta(p)}${gallery?`<p>${esc(p.lead)}</p>`:''}</div>
 </a>`
 const preview=p=>`<div class="story-preview" hidden>
   <div class="filepath">${file(p)}</div>
   ${cover(p.cover)}
   <div class="preview-copy"><h2>${esc(p.title)}</h2><p>${esc(p.lead)}</p></div>
   ${link(path(p),'<kbd>Enter</kbd>'+t('阅读全文','Read article')+icon('arrow',16),'read-story')}
 </div>`
 const search=t('搜索文章','Search posts')
 const keys=`<div class="archive-keys"><kbd>↑</kbd><kbd>↓</kbd>${t('选择','Select')}<kbd>Enter</kbd>${t('打开','Open')}</div>`
 return {title:name,bind:signal=>{
   if(archive.split('/').filter(x=>x!=='grid').join('/')!==target(category,false))filter=''
   archive=target(category,gallery)
   bindArchive(collection,signal)
 },html:`<div class="archive${gallery?' gallery':''}">
   <div class="archive-head"><h1>${name}<i aria-hidden="true"></i></h1><nav aria-label="${t('文章分类','Topics')}">${tabs}</nav><div class="modes">${modes}</div></div>
   <div class="shelf">
     <div class="post-list">
       <div class="legend">${t('文章','Posts')} <output aria-live="polite"></output></div>
       <label class="blog-search">${icon('search',18)}<input type="search" aria-label="${search}" placeholder="${search}" autocomplete="off" spellcheck="false"><kbd>/</kbd></label>
       <div class="stories">${collection.map(row).join('')}</div>
       <p class="no-stories" role="status" hidden>${t('没有找到匹配的文章。','No matching posts.')}</p>
       ${keys}
     </div>
     ${gallery?'':`<div class="preview-pane"><div class="legend">${t('预览','Preview')}</div>${collection.map(preview).join('')}</div>`}
   </div>
 </div>`}
}
export {journal}
