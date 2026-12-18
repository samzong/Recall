import {cutaway} from './plates.js'
import {mark} from './brands.js'
const $=selector=>document.querySelector(selector)
export const smallDocs=matchMedia('(max-width: 860px)')
const guideState={closed:new Set(),top:0,returnY:0}
export function toggleTree(open,restore=false){
 const rail=$('.doc-rail')
 if(!rail)return
 if(open)guideState.returnY=window.scrollY
 rail.classList.toggle('expanded',open)
 $('.rail-trigger').setAttribute('aria-expanded',String(open))
 if(open){
   window.scrollTo(0,0)
   revealCurrent()
 }else if(restore){
   window.scrollTo(0,guideState.returnY)
   $('.rail-trigger').focus({preventScroll:true})
 }
}
function revealCurrent(){
 const list=$('#guide-sections')
 const selected=list?.querySelector('[aria-current=location]')||list?.querySelector('[aria-current=page]')
 if(!selected||!list.clientHeight||!selected.getClientRects().length)return
 const box=list.getBoundingClientRect()
 const area=selected.getBoundingClientRect()
 const group=selected.nextElementSibling
 const bottom=group?.classList.contains('levels')?Math.min(group.getBoundingClientRect().bottom,area.bottom+list.clientHeight*.44):area.bottom
 if(area.top<box.top+6||bottom>box.bottom-6)list.scrollTop+=area.top-box.top-list.clientHeight*.25
}

export function renderGuide({book,commands,view,pages,t,esc,link,icon,inline,markdown,signal}){
 const index=book.indexOf(view)
 const titles=()=>pages.map((p,i)=>i?p.title:t('快速开始','Quick start'))
 const chaptersByTopic=()=>[
  [t('开始使用','Get started'),[0,1,2,3,4]],
  [t('用量与文件记录','Usage and files'),[5,6]],
  [t('同步、分享与撤回','Sync and sharing'),[7,8,9]],
  [t('插件与服务','Extensions and services'),[10,11,12,13]],
  [t('接入应用','Connect an app'),[14,15,16]]
 ]
 function guideRail(i){
  if(book.length===1){
    const anchors=pages[i].parts.map(({label},k)=>link(view+'/'+(k+1),esc(label),'section-link')).join('')
    return `<aside class="doc-rail" id="doc-tree"><nav id="guide-sections" class="contents" aria-label="${t('本页目录','On this page')}">${link(view,icon('docs',18)+titles()[i],'page-link')}<div class="levels">${anchors}</div></nav></aside>`
  }
  const search=t('搜索文档','Search docs')
  return `<aside class="doc-rail" id="doc-tree">
    <label class="guide-search">${icon('search',17)}<input type="search" aria-label="${search}" placeholder="${search}" autocomplete="off" spellcheck="false" aria-controls="guide-sections"><kbd>/</kbd></label>
    <nav id="guide-sections" aria-label="${t('文档目录','Guide chapters')}">${tree(i)}</nav>
  </aside>`
 }
 function tree(i,term=''){
  const exact=commands.get(term)
  const contains=text=>text.toLowerCase().includes(term)
  const labels=titles()
  const groups=chaptersByTopic().map(([name,items],g)=>{
    const list=items.map(j=>{
      const page=pages[j]
      const id=book[j]
      if(exact&&exact!==id)return ''
      const current=i===j
      const matches=exact||!term||[name,labels[j],page.title,page.lead].some(contains)
      const children=page.parts.map(({label,body},k)=>{
        if(exact||(term?!contains(label+' '+body):!current))return ''
        return link(id+'/'+(k+1),esc(label),'section-link')
      }).join('')
      if(!matches&&!children)return ''
      const row=link(id,icon('docs',17)+'<span>'+esc(labels[j])+'</span>','page-link')
      return row+(children?`<div class="levels">${children}</div>`:'')
    }).join('')
    if(!list)return ''
    const open=term||!guideState.closed.has(g)
    return `<details data-topic="${g}" ${open?'open':''}><summary>${esc(name)}${icon('down',14)}</summary>${list}</details>`
  }).join('')
  return groups||`<p class="no-sections" role="status">${t('没有找到匹配的内容。','No matching sections.')}</p>`
 }
 function bindTree(i,signal){
  const field=$('.guide-search input')
  const list=$('#guide-sections')
  const options={signal}
  list.addEventListener('click',event=>{
    const a=event.target.closest('a')
    if(!a||event.metaKey||event.ctrlKey||event.shiftKey||event.altKey)return
    if(smallDocs.matches)toggleTree(false)
    if(a.hash.split('/')[0]==='#'+view&&field?.value){
      field.value=''
      requestAnimationFrame(()=>{if(!signal.aborted)draw()})
    }
  },options)
  smallDocs.addEventListener('change',()=>{toggleTree(false);revealCurrent()},options)
  if(!field)return
  let filter=''
  function remember(){
    if(filter)return
    guideState.closed=new Set([...list.querySelectorAll('details:not([open])')].map(group=>Number(group.dataset.topic)))
    if(list.clientHeight)guideState.top=list.scrollTop
  }
  function draw(){
    remember()
    filter=field.value.trim().toLowerCase()
    list.innerHTML=tree(i,filter)
    list.scrollTop=filter?0:guideState.top
    highlightSection()
    if(!filter)revealCurrent()
  }
  field.addEventListener('input',draw,options)
  signal.addEventListener('abort',remember,{once:true})
  $('.doc-rail').addEventListener('keydown',event=>{
    if(event.isComposing)return
    const items=[...list.querySelectorAll('details[open] a')]
    if(event.key==='Enter'&&event.target===field){
      event.preventDefault()
      const target=items[0]?.nextElementSibling?.querySelector('.section-link')
      if(filter)(target||items[0])?.click()
      else items[0]?.focus()
    }
    if(event.key==='ArrowUp'||event.key==='ArrowDown'){
      event.preventDefault()
      const targets=[field,...items]
      const index=targets.indexOf(event.target)
      targets[(index+targets.length+(event.key==='ArrowUp'?-1:1))%targets.length].focus({preventScroll:true})
      if(document.activeElement!==field)document.activeElement.scrollIntoView({block:'nearest'})
    }
    if(event.key==='Escape'&&field.value){
      event.preventDefault()
      event.stopPropagation()
      field.value=''
      draw()
      field.focus({preventScroll:true})
    }
  },options)
  list.scrollTop=guideState.top
  revealCurrent()
 }
 function guide(i){
  const {title,lead,parts}=pages[i]
  const content=parts.map((part,k)=>`<section id="part-${k+1}">${sectionBody(i,k)}</section>`).join('')
  const topics=chaptersByTopic()
  const groupIndex=topics.findIndex(([,items])=>items.includes(i))
  guideState.closed.delete(groupIndex)
  const order=topics.flatMap(([,items])=>items)
  const pos=order.indexOf(i)
  const before=order[pos-1],after=order[pos+1]
  const next=after===undefined?link('home-1/features',t('生成搜索命令','Build a search command')+icon('arrow')):link(book[after],titles()[after]+icon('arrow'))
  const prev=pos?link(book[before],icon('back')+titles()[before]):''
  const install=i?link('install',t('安装 Recall','Install Recall')):''
  const heading=`<div class="doc-heading"><div class="doc-meta">${topics[groupIndex][0]}${install}</div><h1>${esc(title)}</h1><p>${inline(lead)}</p></div>`
  const body=`${content}<div class="pagination">${prev}${next}</div>`
  const diagram=view==='install'?`<figure class="blueprint"><div class="plate-top"><span>${icon('terminal',19)} ${titles()[i]}</span><span class="plate-progress"></span></div>${cutaway(view,parts,t)}<figcaption class="plate-caption"></figcaption></figure>`:''
  $('#reader').innerHTML=`<div class="atlas">${guideRail(i)}<article>${heading}${diagram}<div class="prose">${body}</div></article></div>`
  document.title=title+' · Recall'
 }
 function sectionBody(i,k){
  const part=pages[i].parts[k]
  let content=markdown(part.body)
  if(view==='install'&&k===0)content=content.replace('Homebrew','<span class="in-text">'+mark('homebrew',19)+'Homebrew</span>').replace('GitHub','<span class="in-text">'+mark('github',19)+'GitHub</span>')
  return '<h2>'+esc(part.label)+'</h2>'+content
 }
 function highlightSection(){
  const active=$('article section.current')
  const id=active?.id.slice(5)
  for(const a of document.querySelectorAll('.section-link')){
    if(id&&a.hash==='#'+view+'/'+id)a.setAttribute('aria-current','location')
    else a.removeAttribute('aria-current')
  }
 }
 function track(){
  const parts=[...document.querySelectorAll('.atlas article section')]
  if(!parts.length)return
  const plate=$('.blueprint')
  const caption=$('.plate-caption')
  const layers=plate?[...plate.querySelectorAll('.sheet')].reverse():[]
  const steps=pages[index].parts
  let active=-1,displayed=-1
  function show(index){
    if(!plate||index===displayed)return
    displayed=index
    const first=Math.floor(index/3)*3
    plate.dataset.level=String(index-first)
    plate.querySelector('.plate-progress').textContent=String(index+1).padStart(2,'0')+' / '+String(steps.length).padStart(2,'0')
    for(const [offset,layer] of layers.entries()){
      const n=first+offset
      layer.parentNode.style.display=steps[n]?'':'none'
      if(!steps[n])continue
      layer.setAttribute('href','#'+view+'/'+(n+1))
      layer.setAttribute('aria-label',steps[n].label)
      layer.querySelector('text').textContent=String(n+1).padStart(2,'0')
    }
    caption.innerHTML=`<b>${String(index+1).padStart(2,'0')}</b>${esc(steps[index].label)}`
  }
  function update(){
    if($('.doc-rail.expanded'))return
    const top=$('header').offsetHeight
    const threshold=top+Math.min(100,innerHeight*.12)
    let index=Math.max(0,parts.findLastIndex(s=>s.getBoundingClientRect().top<threshold))
    if(scrollY>4&&document.documentElement.scrollHeight-scrollY-innerHeight<3){
      const requested=Number(location.hash.split('/')[1])-1
      index=parts[requested]?.getBoundingClientRect().top>=top-2?requested:parts.length-1
    }
    if(active!==index){
      parts[active]?.classList.remove('current')
      active=index
      parts[index].classList.add('current')
      highlightSection()
      if(!$('.guide-search input')?.value)revealCurrent()
    }
    show(index)
  }
  const options={passive:true,signal}
  const list=$('#guide-sections')
  function preview(e){
    const link=e.target.closest('.section-link,.sheet')
    if(!link)return
    const [id,part]=link.getAttribute('href').slice(1).split('/')
    if(id===view&&parts[part-1])show(Number(part)-1)
  }
  for(const el of [list,plate].filter(Boolean)){
    el.addEventListener('mouseover',preview,options)
    el.addEventListener('focusin',preview,options)
    el.addEventListener('mouseleave',update,options)
    el.addEventListener('focusout',update,options)
  }
  document.addEventListener('scroll',update,options)
  window.addEventListener('resize',update,options)
  window.addEventListener('hashchange',update,options)
  update()
 }
 guide(index)
 return ()=>{
  bindTree(index,signal)
  track()
 }
}
