import {mark} from './brands.js'
import {insights,bindInsights} from './insights.js'
import {team,bindTeam} from './team.js'
export {features,bindFeatures,destination}
const icon=path=>`<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${path}"/></svg>`
const arrow=icon('M3 12h17m-7-7 7 7-7 7')

let transferToClaude=true
const ids={features:'find-matches',resume:'resume-preview',team:'team-preview',history:'history-preview',usage:'usage-preview',mcp:'ask-agent',install:'get-recall'}
function destination(hash){
 return document.getElementById(ids[hash])
}
function searchArea(t,svg){
 const tools=[['','recall',t('不限工具','All tools')],['claude-code','claude','Claude Code'],['codex','codex','Codex'],['opencode','opencode','OpenCode'],['cursor','cursor','Cursor']]
 const label=t('输入记得的词或文件名','Enter a word or a filename')
 return `<section id="find-matches" class="fx-row">
   ${heading(t('一个词，找回原话','Find the message you remember'),t('输入关键词，复制生成的命令，在自己的终端搜索。网页不会读取你的会话。','Enter a keyword and run the commands in your terminal. This page has no access to your sessions.'))}
   <div class="builder">
    <div class="query-pane">
     <label>${svg('search',24)}<input placeholder="${label}" aria-label="${label}" type="search" autocomplete="off" spellcheck="false"></label>
     <div class="tool-filter" role="group" aria-label="${t('筛选本地工具','Filter local tools')}">${tools.map(([id,logo,name])=>`<button data-filter="${id}" type="button" aria-pressed="${!id}">${mark(logo,19)}${name}</button>`).join('')}</div>
    </div>
    <div class="shell-preview"><div>${svg('terminal',18)}Bash / Zsh</div>
     <div class="generated" aria-live="polite"></div>
     <p>${t('在 Git 仓库内运行。装有 Team 时，搜索词可能发往团队服务，团队结果可能超出本地筛选范围。','Run these commands in a Git repository. With Team installed, searches can reach Team. Team results can fall outside local filters.')}</p>
    </div>
   </div>
 </section>`
}
function bindSearch(node,signal,command,previous){
 const query=node.querySelector('input[type=search]')
 const tools=node.querySelectorAll('[data-filter]')
 const preview=node.querySelector('.generated')
 if(previous){
   query.value=previous.querySelector('input[type=search]').value
   const selected=previous.querySelector('[data-filter][aria-pressed=true]').dataset.filter
   for(const tool of tools)tool.setAttribute('aria-pressed',String(tool.dataset.filter===selected))
 }
 function draw(){
   const text=query.value.trim()
   const source=node.querySelector('[data-filter][aria-pressed=true]').dataset.filter
   const filter=source?' --source '+source:''
   const quoted="'"+text.replaceAll("'","'\\''")+"'"
   const line=`recall search --messages${filter} -- ${quoted}`
   preview.innerHTML=command('recall sync')+(text?command(line):'')
 }
 for(const tool of tools)tool.addEventListener('click',()=>{
   for(const option of tools)option.setAttribute('aria-pressed',String(tool===option))
   draw()
   if(!query.value.trim())query.focus({preventScroll:true})
 },{signal})
 node.addEventListener('input',draw,{signal})
 draw()
}
function bridge(){
 const bands=Array.from({length:23},(_,i)=>{
   const offset=i-11
   const path=`M66 ${91+offset*1.2}C172 ${91+offset*14} 297 ${91-offset*13} 440 ${91-offset*.8}`
   return `<path d="${path}" opacity="${.24+(i%4)*.115}"/><path class="packet" pathLength="100" stroke-dasharray="1.2 100" style="--time:${2+i%5*.35}s;--shift:-${i*.73}s" d="${path}"/>`
 }).join('')
 return `<svg viewBox="0 0 500 182" aria-hidden="true" stroke="currentColor" fill="none" stroke-width="1" stroke-linecap="round">${bands}</svg>`
}
function continuation(t){
 return `<section id="resume-preview" class="fx-row fx-reverse">
  ${heading(t('换个工具接着聊','From Codex to Claude Code'),t('在原工具里续聊，或者让另一个工具接手。确认前，你可以先检查启动命令或交接内容。','Resume in the original tool or hand the task to another one. Review the command or the handoff before you confirm.'))}
  <div class="handoff">
   <div class="fx-switch"><button data-transfer="0">${t('回到 Codex','Resume in Codex')}</button><button data-transfer="1">${t('交给 Claude Code','Hand off to Claude Code')}</button></div>
   <div class="handoff-figure" aria-hidden="true">${bridge()}<span>${mark('codex',51)}</span><span></span></div>
   <div class="handoff-caption" aria-live="polite"></div>
  </div>
 </section>`
}
function transfer(panel,t,signal){
 function render(){
   const next=transferToClaude
   panel.querySelectorAll('[data-transfer]').forEach(el=>el.setAttribute('aria-pressed',next==Number(el.dataset.transfer)))
   panel.querySelector('.handoff-figure span:last-child').innerHTML=mark(next?'claude':'codex',51)
   panel.querySelector('.handoff-caption').innerHTML=next?`
    <strong><kbd>Enter</kbd> → <kbd>h</kbd>${t('新会话','New session')}</strong>
    <p>${t('Claude Code 会收到会话信息、最后一条请求的前 1,000 个字符和调取原文的方法。','Claude Code gets the session details, up to 1,000 characters of your last request and instructions for retrieving the transcript.')}</p>
    `:`
    <strong><kbd>Ctrl</kbd> + <kbd>R</kbd>${t('原会话','Original session')}</strong>
    <p>${t('在 Codex 中继续原来的对话。需要本机已安装 Codex，且仍保留支持续聊的原始会话。','Reopen the original Codex session. You need Codex installed and the original, resumable session on this computer.')}</p>
    `
 }
 panel.querySelector('.fx-switch').addEventListener('click',e=>{
   const el=e.target.closest('[data-transfer]')
   if(!el)return
   transferToClaude=el.dataset.transfer==='1'
   render()
 },{signal})
 render()
}
function heading(title,description){
 return `<div class="fx-copy"><h2>${title}</h2><p>${description}</p></div>`
}
function features(t,svg,command){
 return `  <div class="fx-inner">${searchArea(t,svg)}${continuation(t)}</div>
  <section id="team-preview">${team(t,command)}</section>
  <div id="insights">${insights(t,command)}</div>
  <div class="fx-inner">
   <section class="fx-row fx-reverse" id="ask-agent">
    ${heading(t('让 Agent 引用原话','Let your agent quote the source'),t('通过 Recall 的只读 MCP 服务，Agent 可以查找其他工具里的对话，读完上下文再回答。','Your agent can use Recall’s read-only MCP server to find messages from other tools and read the surrounding conversation before answering.'))}
    ${citation(t)}
   </section>
   <section class="fx-row" id="get-recall">
    <div class="fx-copy"><h2>${t('安装 Recall','Install Recall')}</h2><p>${t('在终端运行 <code>recall</code>，后台建立本地索引。离线也能搜，无需 API 密钥。','Run <code>recall</code> in your terminal to index sessions in the background. Search offline without an API key.')}</p></div>
    <div class="fx-install"><div>${mark('homebrew',24)}Homebrew</div>
    ${command('brew install samzong/tap/recall')}
    <div class="resources"><a href="#install">${t('开始使用','Get started')}${arrow}</a><a href="https://github.com/samzong/Recall/releases/latest" target="_blank" rel="noreferrer">${mark('github',18)}macOS / Linux / Windows${svg('external',14)}</a></div></div>
   </section>
  </div>`
}
function bindFeatures(node,signal,t,command,previous){
 bindTeam(node.querySelector('#team-preview'),signal)
 bindInsights(node.querySelector('#insights'),signal)
 bindSearch(node.querySelector('.builder'),signal,command,previous)
 transfer(node.querySelector('.handoff'),t,signal)
 const observer=new IntersectionObserver(list=>{
   for(const entry of list)entry.target.classList.toggle('fx-visible',entry.isIntersecting)
 })
 node.querySelectorAll('.fx-row').forEach(row=>observer.observe(row))
 signal.addEventListener('abort',()=>observer.disconnect(),{once:true})
}
function wire(d){
  return `<svg class="fx-wire" viewBox="0 0 100 100" preserveAspectRatio="none" fill="none" aria-hidden="true">
    <path d="${d}" vector-effect="non-scaling-stroke"/>
    <path d="${d}" pathLength="100" stroke-dasharray="14 100" vector-effect="non-scaling-stroke"/>
  </svg>`
}

function citation(t){
 return `<div class="fx-agent">
   <div class="fx-network">
    <div class="fx-origins">${[['gemini','Gemini CLI'],['opencode','OpenCode']].map(([id,name])=>`<span class="fx-hit">${mark(id,22)}${name}</span>`).join('')}</div>
    <div class="fx-join">${wire('M0 25 C55 25 45 50 100 50')}${wire('M0 75 C55 75 45 50 100 50')}</div>
    <div class="fx-node fx-core">${mark('recall')}<span>Recall</span></div>
    <div class="fx-link">${wire('M0 50 H100')}<span>${mark('modelcontextprotocol')}MCP</span></div>
    <div class="fx-node fx-clients">${mark('claude',26,'Claude Code')}${mark('codex',26,'Codex')}${mark('cursor',26,'Cursor')}<span>Agent</span></div>
   </div>
   <p><code>search_messages</code> → <code>get_session</code></p>
   <small>${t('Agent 可能把查到的消息发给模型提供商。','Your agent can send retrieved messages to its model provider.')}</small>
 </div>`
}
