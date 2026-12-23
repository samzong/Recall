# Why I built Recall

Before I sat down to write this, I asked an AI assistant to look through my old coding sessions with Recall. We searched the Recall project and came up empty on one detail. Where did I pick the name “Recall”?

## Where did those two documents come from?

The first session we found in the project was from April 9. I asked Claude Code to read two design documents so we could get to work.

Hang on. If we already had two design documents, where was the conversation that got us there?

We widened the search to all projects and went back a little further. There it was. I’d started Claude Code one directory up to talk through an idea for a new product. We discussed the tech stack and the interface. I picked the name Recall. A while later, I asked Claude to create the repository.

The conversation I wanted was older than the directory I’d been looking in.

I run into variations of this all the time. I use Codex and OpenCode on the same project. A few months later, I might be spending most of my time in another tool. Sometimes I open a separate Git worktree for a change and delete the directory once the code is in.

Two months on, I can still remember discussing an idea. I might even remember thinking it sounded like too much trouble. Which directory was I in? Which assistant was I talking to? Now you’re asking a lot.

That day in April, Claude Code asked what I’d most often want to search for. I picked “a particular conversation.”

I like the word “particular.” I know the conversation happened. Show me a few lines and I’ll recognize it. Ask me who was there, when it happened and where, and I draw a blank.

## Three adapters on day one

If I have to remember which assistant I was using before I can search, I’ve only solved half the problem. So I gave each tool its own little piece of code to read its records. In the [first implementation](https://github.com/recall-org/Recall/blob/e4af6774ecf21f75a9fd72393daed6cdd1c53df5/src/adapters/mod.rs), the interface was called `SourceAdapter`. It had three methods. Two gave me a name and a short label. The third, `scan`, went out and brought the conversations back.

Claude Code, OpenCode and Codex each had one. Each adapter knew where to look and which messages belonged together. What came back was a list of sessions, each with the original tool’s session ID and a record of who said what and, where available, when. From there, the same code could put them in a local SQLite index. One `recall search` could turn up words I’d used in any of the three, even offline.

I’d wanted one less thing to remember. A nice consequence was that someone who knew a tool I’d never used could start with that one interface and add it to Recall.

By 1.0, [the table had 44 sources](https://github.com/recall-org/Recall/blob/v1.0.0/README.md). I’m rather fond of the gaps in it. Take Zed and Warp. Recall can read their conversations. Look over in the Resume column and you’ll see a dash. Being able to read yesterday’s file tells me very little about whether I can get an assistant back into yesterday’s state.

I can’t imagine using 44 tools. But if I used one last year and switched to another this year, I want both in the table. Especially the old one. I might never open it again and still want to find something we discussed.

## I had one more thing to say

My April 9 design ended when I could find and read the conversation. By the next day, I wanted one more step.

Suppose we’d put an idea aside because supporting old versions made it too complicated. Today I want to add one sentence. “We can drop support for the old versions now. What do you think?”

Good thing we kept the original session ID. With `recall session resume`, Recall asks the original tool to reopen that session if it supports resuming. I don’t have to explain how we got there.

Sometimes the whole reason I want to try Codex is that I’ve spent half a day going in circles with Claude Code. For that I use `recall session handoff`. Codex starts fresh with the title, an excerpt from my last request and instructions for looking up the original in Recall. It can check my wording and still take a fresh look.

If I left home with a different laptop, I might want to search last night’s discussion there. With `recall remote sync`, both computers exchange sessions through storage I configure. I choose what each one uploads. I can search the copy on the laptop. Whether the original tool can pick up there is a separate question.

And if I just want a friend’s opinion, why ask them to install anything? For a conversation I can make public, `recall session share` gives me a web page I can send them. This is one step where I want to slow down and reread the code, the paths and the names before I publish.

## How often do I use those skills I installed?

I’ve installed quite a few skills, little sets of instructions an assistant can reuse. Every time I install one I think, I’m going to use this all the time.

That’s why I like the bottom of the Skills tab in `recall usage`. There they are, all the skills with no trace of use in the period I picked. Further up I can see which ones the assistant called directly and which ones it read. A skill counts once per session. If I have to look up the instructions ten times while debugging a single problem, giving it ten points for popularity feels a bit generous.

Another question I often have is “Who touched this file?” Search for the filename and you’ll find every discussion of it. “Please leave this file alone” is a perfectly good match.

I connected my assistant to Recall over MCP so it can query the index itself. One tool, `file_history`, takes a repository and a file path. It looks for recorded operations on the file, even from sessions that started in another directory. From there I can read what we said just before the edit. If the original tool left no record of an operation, Recall can’t fill in the gap.

I keep coming back to little features like these. I thought a filename search would do. Then I wanted to know what I’d actually agreed to before the edit.

## Tools other people brought to Recall

In [pull request #2](https://github.com/recall-org/Recall/pull/2), [@hsiaoa](https://github.com/hsiaoa) added both Gemini CLI and Kiro CLI. [@Alex-ai-future](https://github.com/Alex-ai-future) added Cline. [@frankekn](https://github.com/frankekn) made OpenCode sync incremental, and [@delete-cloud](https://github.com/delete-cloud) followed a change in its storage format. The work goes on long after a new row appears in that table.

Thank you to [@jugrajsingh](https://github.com/jugrajsingh) for letting people exclude paths, [@KurosawaGeeker](https://github.com/KurosawaGeeker) for bringing session workflows to the command line, [@paulamas00](https://github.com/paulamas00) for clearer shortcut hints and [@Yevanchen](https://github.com/Yevanchen) for the summary at the top of a shared page. And thanks to [@zhexulong](https://github.com/zhexulong) and [wsl2-2004](https://github.com/recall-org/Recall/commit/4a7a561fa55e3f903afade3f80deff809d6e7b37) for their early work analyzing sessions. I’ll come back to Reflect in the post about extensions.

## Question 36

The first version of Recall had semantic search alongside keyword search. If I can barely remember what I said, asking me to guess the exact words is a bit much. Of course I wanted to find a conversation by describing the gist of it.

Then I tried it. The first time around, I had to wait ages for the model to turn old messages into vectors. Looking back at those April conversations, I was full of ideas for making the wait bearable. Can I at least see how many messages there are? Can we skip the oldest ones? If keyword search already works, can we do the rest in the background?

We did end up moving that work into the background.

In September, I wanted to think through what belonged in Recall. I asked Codex to interview me one question at a time. I’d answer yes or no and elaborate whenever I had more to say.

Question 36 was a long one. The gist was that full-text search and local semantic search both belonged in the core of Recall. The algorithms could change, but searching had to work without a cloud model. Did I agree?

I wrote one word.

> Yes.

By December, I’d shipped the fourth release candidate for Recall 1.0 and was thinking about cutting semantic search altogether. I’d already switched it off on my own computer.

That told me very little about how useful it was to anyone else. If you remember the gist and none of the words, losing semantic search makes life harder. Keeping it meant figuring out how to rank two kinds of results together, maintaining another index in the background and handling upgrades for existing users.

To me, shipping 1.0 meant that if you wrote a script using today’s commands, it still had to work after the next minor update. Semantic search already had commands of its own. If I wasn’t sure I wanted to maintain them, why make that promise?

In the end, [I took it out](https://github.com/recall-org/Recall/pull/452).

## I want to keep that “yes”

Reading question 36 again, I realize I only changed my mind about half of it. I was willing to let semantic search go. I still want to be able to search conversations on my own computer when the internet goes down.

If I sat down today and told this story from the code that shipped in Recall 1.0, I could easily cast myself as someone who thought keyword search was enough all along.

I’m glad I can still find that “yes” from September.

In a single conversation, an AI assistant can suggest several ways to solve a problem. Months later, they all sound familiar. We did discuss them. But which one did I agree to? Does the reason I agreed still hold?

That’s why, when I ask an assistant to look through my old sessions, I want it to take me back to the exchange as well as give me a summary.

Sometimes the AI writes hundreds of words and I write one. A few months later, that one word is the one I need.
