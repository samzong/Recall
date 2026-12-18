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
 const load=async post=>({...post,...split(await read(fileFor(post.id,language)))})
 const headline=p=>esc(p.title).replace(/^(.{1,12}，)(.+)$/,'<span class="phrase">$1</span><span class="phrase">$2</span>')
 const teaser=p=>`<span class="topic">${topic(p)}</span><h2>${headline(p)}</h2>`
 if(current){
   const p=await load(current)
   const index=posts.indexOf(current)
   const following=posts.slice(index+1).concat(posts.slice(0,index))
   const related=await Promise.all([following.find(q=>q.topic===current.topic),following.find(q=>q.topic!==current.topic)].filter(Boolean).map(load))
   const body=text=>text.split(/^```team-architecture\n([\s\S]*?)\n```$/m).map((part,i)=>i%2?teamArchitecture(t):markdown(part)).join('')
   const chapters=p.parts.map((s,i)=>`<section id="part-${i+1}"><h2>${esc(s.label)}</h2>${body(s.body)}</section>`).join('')
   const html=`<article class="edition">
    <div class="article-links">${link(archive,icon('back',16)+name)}</div>
    <div class="story-head"><div>
     ${link('blogs/'+p.topic,topic(p),'topic')}
     <h1>${headline(p)}</h1><p>${inline(p.lead)}</p></div>${cover(p.cover||p.id)}
    </div>
    <div class="article-body">
     ${chapters}
     ${p.source?`<div class="references"><a href="${esc(p.source)}" target="_blank" rel="noreferrer">${icon('connect',16)}${t('原始资料','Source')}${icon('external',14)}</a></div>`:''}
    </div>
   </article>
   ${related.length?`<section class="continue"><div class="read-on"><h2>${t('接着读','Keep reading')}</h2>${link('blogs',t('所有文章','All posts')+icon('arrow',17))}</div>
   <div>${related.map(q=>link(path(q),cover(q.cover||q.id)+`<div>${teaser(q)}</div>`,'related')).join('')}</div></section>`:''}`
   return {html,title:p.title}
 }
 const selections=[['',t('全部','All')],...Object.entries(topics).filter(([id])=>posts.some(p=>p.topic===id)).map(([id,pair])=>[id,t(...pair)])]
 const gallery=part==='grid'||layout==='grid'
 const target=(id,grid)=>['blogs',id,grid?'grid':''].filter(Boolean).join('/')
 archive=target(category,gallery)
 const tabs=selections.map(([id,label])=>`<a href="#${target(id,gallery)}" ${id===category?'aria-current="page"':''}>${label}</a>`).join('')
 const modes=[false,true].map(mode=>{
   const label=mode?t('封面网格','Grid view'):t('精选与列表','Featured and list view')
   return `<a href="#${target(category,mode)}" title="${label}" aria-label="${label}" ${mode===gallery?'aria-current="page"':''}>${layoutIcon(mode)}</a>`
 }).join('')
 const collection=await Promise.all(posts.filter(p=>!category||p.topic===category).map(load))
 const row=p=>link(path(p),`${cover(p.cover||p.id)}<div class="summary">${teaser(p)}<p>${inline(p.lead)}</p><span class="read-story">${t('阅读全文','Read article')}${icon('arrow',19)}</span></div>${icon('arrow',23)}`,'story')
 return {title:name,html:`<div class="archive${gallery?' gallery':''}">
   <div class="archive-head"><h1>${name}</h1><nav aria-label="${t('文章分类','Topics')}">${tabs}</nav><div class="modes">${modes}</div></div>
   <div class="stories">${collection.map(row).join('')}</div>
 </div>`}
}
export {journal}
