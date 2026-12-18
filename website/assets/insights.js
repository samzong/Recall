import {mark} from './brands.js'

const selection={history:0,usage:0}
function illustration(id,draw){
 const paint=`ri-${id}`
 return `<svg viewBox="0 0 96 88" fill="none" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
   <defs>
    <linearGradient id="${paint}" x2=".38" y2="1"><stop stop-color="#a5e8ff"/><stop offset=".47" stop-color="#779eff"/><stop offset="1" stop-color="#3954d7"/></linearGradient>
    <linearGradient id="${paint}-sheet" x2=".45" y2="1"><stop stop-color="#fff"/><stop offset="1" stop-color="#b7cefc"/></linearGradient>
    <linearGradient id="${paint}-back" x2=".32" y2="1"><stop stop-color="#718dff"/><stop offset="1" stop-color="#182872"/></linearGradient>
   </defs>
   ${draw(`url(#${paint})`,`url(#${paint}-sheet)`,`url(#${paint}-back)`)}
 </svg>`
}
const file=illustration('folder',(blue,paper,shadow)=>`
 <g transform="rotate(-8 48 44)">
  <path d="M10 67V22a6 6 0 0 1 6-6h18q3 0 5 3l5 7h31a6 6 0 0 1 6 6v35a6 6 0 0 1-6 6H16a6 6 0 0 1-6-6Z" fill="${shadow}" stroke="#90a8ff"/>
  <rect x="20" y="18" width="50" height="48" rx="4" fill="#658bdf" transform="rotate(-7 45 42)"/>
  <g transform="rotate(6 48 42)">
   <rect x="24" y="13" width="50" height="52" rx="4" fill="${paper}" stroke="#fff"/>
   <path d="M32 22h22m-22 6h34m-34 6h15" stroke="#20376f" stroke-width="2.5"/>
  </g>
  <path d="m11 68 8-26q1-4 6-4h58q6 0 4 6l-8 25q-1 4-6 4H16q-6 0-5-5Z" fill="${blue}" stroke="#b7dfff"/>
  <path d="M22 42h61" stroke="#e4fcff" opacity=".65"/>
  <path d="M28 62h14" stroke="white" stroke-width="3.3"/>
 </g>`)
const detail=illustration('inspect',(blue,paper,shadow)=>`
 <rect x="23" y="14" width="47" height="61" rx="6" transform="rotate(8 46 44)" fill="${shadow}" stroke="#85acff"/>
 <g transform="rotate(-9 40 41)">
  <rect x="16" y="10" width="47" height="62" rx="5" fill="${paper}" stroke="#fff"/>
  <path d="M25 22h18M25 30h29M25 38h22M25 46h9M25 54h12" stroke="#5874b7" stroke-width="3"/>
 </g>
 <path d="m70 59 13 14" stroke="#293d99" stroke-width="10"/>
 <path d="m70 57 13 14" stroke="#87aaff" stroke-width="8"/>
 <path d="m71 56 12 13" stroke="#c3e7ff" stroke-width="2"/>
 <circle cx="56" cy="45" r="21" fill="${blue}" stroke="#b7dfff"/>
 <circle cx="56" cy="45" r="15.5" fill="${shadow}" stroke="#eaf5ff" stroke-width="2.5"/>
 <path d="m53 40-5 5 5 5m6-10 5 5-5 5" stroke="white" stroke-width="2.5"/>`)
const thread=illustration('discussion',(blue,paper,shadow)=>`
 <g transform="rotate(7 54 49)">
  <path d="M32 29h44q10 0 10 10v19q0 10-10 10h-2v10L60 68H32q-10 0-10-10V39q0-10 10-10Z" fill="${shadow}" stroke="#9ab3ff"/>
  <path d="M44 53h29m-19 7h19" stroke="#bbd8ff" stroke-width="2.5"/>
 </g>
 <g transform="rotate(-7 38 36)">
  <path d="M20 13h39q12 0 12 12v19q0 12-12 12H37L20 67l2-11h-2Q8 56 8 44V25q0-12 12-12Z" fill="${blue}" stroke="#b7dfff"/>
  <path d="M13 23q1-6 9-6h36" stroke="#e2fcff" opacity=".85"/>
  <g fill="${paper}"><circle cx="26" cy="34" r="4"/><circle cx="39" cy="34" r="4"/><circle cx="52" cy="34" r="4"/></g>
 </g>`)
const copy=(title,description)=>`<div class="fx-copy"><h2>${title}</h2><p>${description}</p></div>`

function choices(key,label,items){
  return `<div class="ri-choice" role="group" aria-label="${label}">
    ${items.map(({icon,name},i)=>`<button type="button" data-pick="${i}" aria-pressed="${selection[key]===i}" aria-controls="ri-${key}"><span>${icon}</span>${name}</button>`).join('')}
  </div>`
}

function panels(key,items){
  return `<figcaption id="ri-${key}" aria-live="polite">
    ${items.map(({body},i)=>`<div class="ri-panel" ${selection[key]===i?'':'inert'}>${body}</div>`).join('')}
  </figcaption>`
}

function trace(t){
  const stages=[
    {icon:file,name:t('文件路径','File path'),tool:'file_history',
     text:t('Agent 按仓库和文件路径查找已记录的操作，也能找到从其他项目发起的会话。','Your agent looks up recorded operations by repository and file path, even for conversations that started in another project.'),fields:'target_project · path'},
    {icon:detail,name:t('操作记录','Operation'),tool:'get_session',
     text:t('Agent 核对当时执行的操作，区分读取和写入。只在对话里提到文件，不能证明改过它。','Your agent checks whether the tool read or wrote the file. A mention in a conversation alone cannot prove a change.'),fields:'session_id · event_ref'},
    {icon:thread,name:t('相关对话','Conversation'),tool:'get_session',
     text:t('如果这次操作关联了讨论，Agent 可以读前后几条消息，查找当时的修改原因。','If the operation links to a discussion, your agent can read the surrounding messages to find out why the file changed.'),fields:'session_id · around_seq'}
  ]
  for(const stage of stages)stage.body=`<p>${stage.text}</p><details><summary>${mark('modelcontextprotocol',17)}${t('查看 MCP 调用','MCP details')}</summary><code>${stage.tool}</code><span>${stage.fields}</span></details>`
  return `<figure class="ri-trace" data-view="history">
    ${choices('history',t('追溯文件操作','Trace a file operation'),stages)}
    ${panels('history',stages)}
  </figure>`
}

function usage(t,command){
  const tools=[
    {name:t('全部工具','All tools'),icon:mark('recall',27),source:'',
     text:t('只统计各工具实际记录的 Token 数。没有用量记录的工具不会计入总数。','Totals include only recorded tokens. Tools without usage records do not contribute to the total.')},
    {name:'Codex',icon:mark('codex',27),source:'codex',
     text:t('Codex 的输出包含推理 Token。Recall 将推理部分单独统计，避免重复计数。','Codex includes reasoning tokens in its output count. Recall separates them so that each token counts once.')},
    {name:'Claude Code',icon:mark('claude',27),source:'claude-code',
     text:t('Claude Code 分别记录输入、输出、缓存读取和缓存写入。Recall 在项目报告中汇总这四项。','Claude Code records input, output, cache reads and cache writes separately. Recall includes all four in project totals.')},
    {name:'Copilot Chat',icon:mark('copilot',27),source:'copilot-chat',
     text:t('Recall 只统计 VS Code 在本机聊天记录中保存的 Copilot Chat Token 数。','Recall counts only the Copilot Chat tokens that VS Code records locally.')}
  ]
  for(const tool of tools)tool.body=`<p>${tool.text}</p>${command('recall usage --projects --time 7d'+(tool.source?' --source '+tool.source:''))}`
  const wires=tools.map((_,i)=>`<path pathLength="100" d="M${(i+.5)*100} 0C${(i+.5)*100} 54 200 14 200 68"/>`).join('')
  return `<figure class="ri-usage" data-view="usage">
    ${choices('usage',t('按工具比较项目用量','Compare project usage by tool'),tools)}
    <svg class="ri-wires" viewBox="0 0 400 68" preserveAspectRatio="none" fill="none" aria-hidden="true">${wires}</svg>
    ${panels('usage',tools)}
  </figure>`
}

export function insights(t,command){
  return `<div class="fx-inner">
    <section class="fx-row fx-reverse" id="history-preview">
      ${copy(t('谁动过这个文件？','Which sessions touched this file?'),t('接入 Recall 后，把文件路径发给 Agent，问它「哪些会话改过这个文件？当时为什么改？」','Once you connect your agent to Recall, give it a file path and ask, “Which sessions changed this file, and why?”'))}
      ${trace(t)}
    </section>
    <section class="fx-row" id="usage-preview">
      ${copy(t('各项目的 Token 用量','Token usage by project'),t('选择工具，在终端运行命令，打开用量面板，比较各项目最近 7 天的 Token 用量。Recall 不估算缺失的用量或费用。','Choose a tool and run the command in your terminal. The usage view compares projects over the last seven days. Recall never estimates missing counts or costs.'))}
      ${usage(t,command)}
    </section>
  </div>`
}

export function bindInsights(node,signal){
  for(const view of node.querySelectorAll('[data-view]')){
    const buttons=view.querySelectorAll('[data-pick]')
    const panels=view.querySelectorAll('.ri-panel')
    for(const button of buttons)button.addEventListener('click',()=>{
      const i=Number(button.dataset.pick)
      selection[view.dataset.view]=i
      buttons.forEach((el,j)=>el.setAttribute('aria-pressed',i===j))
      panels.forEach((el,j)=>{el.inert=i!==j;if(el.inert)el.querySelector('details[open]')?.removeAttribute('open')})
    },{signal})
  }
}
