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
function searchArea(t,svg,command){
 const tools=[['','recall',t('全部工具','All tools')],['claude-code','claude','Claude Code'],['codex','codex','Codex'],['opencode','opencode','OpenCode'],['cursor','cursor','Cursor']]
 const label=t('输入记得的词或文件名','Keyword or filename')
 return `<section id="find-matches" class="fx-row">
   ${heading(t('一个词，找回原话','Find the message you remember'),t('输入关键词，再把下面的命令依次复制到终端运行。网页不会读取你的会话。','Enter a keyword, then run the commands in order in your terminal. This page has no access to your sessions.'))}
   <div class="builder">
    <div class="query-pane">
     <label>${svg('search',24)}<input placeholder="${label}" aria-label="${label}" type="search" autocomplete="off" spellcheck="false"></label>
     <div class="tool-filter" role="group" aria-label="${t('筛选本地工具','Filter local tools')}">${tools.map(([id,logo,name])=>`<button data-filter="${id}" type="button" aria-pressed="${!id}">${mark(logo,19)}${name}</button>`).join('')}</div>
    </div>
    <div class="shell-preview"><div>${svg('terminal',18)}Bash / Zsh</div>
     <div class="steps">
       <div><h3>${t('更新本机索引','Update the local index')}</h3>${command('recall sync')}</div>
       <div><h3>${t('搜索原文','Search messages')}</h3><div class="generated" aria-live="polite"></div><div class="empty-query">${t('输入关键词后，这里会显示搜索命令。','Enter a keyword above to generate the search command.')}</div></div>
     </div>
     <p>${t('在 Git 仓库里，两条命令默认只处理当前项目的本地会话。仓库外默认覆盖所有项目。','In a Git repository, both commands default to local sessions in that project. Outside a repository, they cover all projects.')}</p>
     <p>${t('如果另装了 Recall Team，搜索词可能发往团队服务。团队结果可能超出所选项目和工具。','If you installed Recall Team separately, your search can send keywords to Team. Team results can include other projects and tools.')}</p>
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
   preview.innerHTML=text?command(line):''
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
  ${heading(t('继续聊，或换个工具','Resume or switch tools'),t('在终端运行 <code>recall</code>，选中一段对话。确认前，你可以检查启动命令或交接内容。','Run <code>recall</code> in your terminal and select a conversation. Review the command or handoff before you confirm.'))}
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
    <strong><kbd>Enter</kbd> → <kbd>h</kbd> ${t('新会话','New session')}</strong>
    <p>${t('按 Enter 打开原文，再按 h 选择已安装的 Claude Code。新会话会收到会话信息、最后一条请求的前 1,000 个字符和调取原文的方法。','Open the conversation with Enter. Press h and select Claude Code if installed. The new session gets session details, up to 1,000 characters of your last request and instructions to retrieve the original messages.')}</p>
    `:`
    <strong><kbd>Ctrl</kbd> + <kbd>R</kbd> ${t('原会话','Original session')}</strong>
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
 return `  <div class="fx-inner">${searchArea(t,svg,command)}${continuation(t)}</div>
  <section id="team-preview">${team(t,command)}</section>
  <div id="insights">${insights(t,command)}</div>
  <div class="fx-inner">
   <section class="fx-row fx-reverse" id="ask-agent">
    <div class="fx-copy">
     <h2>${t('让 Agent 引用原话','Let your agent quote the source')}</h2>
     <p>${t('Agent 通过 MCP 查找原话，再读前后文。MCP 查询不会自动更新本机索引。要查最新对话，先运行 <code>recall sync --project all</code>。','Your agent can find a message and read its context through MCP. MCP queries don’t refresh the local index. For recent conversations, run <code>recall sync --project all</code> first.')}</p>
     <a class="agent-setup" href="https://github.com/samzong/Recall/blob/main/${t('README.zh-CN.md#接入-agent','README.md#connect-an-agent')}" target="_blank" rel="noreferrer">${t('接入 Agent','Connect an agent')}${svg('external',14)}</a>
    </div>
    ${citation(t)}
   </section>
   <section class="fx-row" id="get-recall">
    <div class="fx-copy"><h2>${t('安装 Recall','Install Recall')}</h2><p>${t('安装后，在终端运行 <code>recall</code>。Recall 会在后台建立本地索引。离线也能搜，无需 API 密钥。','After installation, run <code>recall</code> in your terminal. Recall indexes local sessions in the background. Search offline without an API key.')}</p></div>
    <div class="fx-install"><div>${mark('homebrew',24)}Homebrew</div>
    ${command('brew install samzong/tap/recall')}
    <div class="resources"><a href="#install/2">${t('首次搜索','First search')}${arrow}</a><a href="https://github.com/samzong/Recall/releases/latest" target="_blank" rel="noreferrer">${mark('github',18)}${t('下载','Download')} · macOS / Linux / Windows${svg('external',14)}</a></div></div>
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
 node.querySelectorAll('.fx-row,#team-preview').forEach(row=>observer.observe(row))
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
