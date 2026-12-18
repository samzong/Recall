# When your teammate codes with AI too

Say I spend an afternoon trying something with Codex. It goes nowhere. I commit nothing. Six months later, you have the same idea. How do you find out I already tried it?

## Who gets the link?

Back in June, I ran into a frustrating little problem while working with someone else. I could read a conversation in Codex on my own computer. I wanted them to see it too. What was the easiest way to do that?

I already knew how to find the conversation in Recall. I wanted to pick it, turn it into a web page and send them the link. Ideally they wouldn’t even need to install Recall.

That’s how Share works today with `recall session share`. It publishes a public page. I’m happy to use it for a conversation I’ve read through and cleared for anyone to see. I’d think twice about putting an internal project discussion there.

But even if I made a link that only my teammates could open, I’d still have a problem.

The moment I send the link, I have to know who’s going to need it.

## Six months later, you search for a filename

Imagine you’re reading some code that fetches data in batches. It used to fetch everything in one go. The new version makes more requests and it’s harder to follow. You’re working on this file anyway. Why not simplify it?

Who do you ask first?

You might look through the Git history and find my name. You ask me. Chances are I’ll open Recall and search for the file myself. With a bit of luck, I’ll find the data we tested with and the exact point where the old approach broke. Then I’ll paste a few lines into our chat.

What if my name never shows up in Git?

Maybe I tried fetching everything at once on a different branch, gave up on the idea and deleted the branch. Nothing I wrote made it into that file. What in its history would ever lead you to me?

That’s the part of working with AI on a team that interests me. Two people can spend hours thinking through the same problem with their assistants. Neither has any idea the other even thought about it.

## You might never need this if you sit together

If the two of us maintain a little project together, you can turn around and ask me. I’m thinking of the person on call at 2 a.m., two changes of ownership later, staring at an error with no idea who to wake up. Or the maintainer of a shared library who wants to change a default. Has anyone in the dozen projects using it already tried that?

I want you to be able to start with the one clue you have. A filename. An error message.

When I started working on Recall Team in December, I put the choice at the project level. Pick the projects you’re willing to sync. Ask me to stop at the end of every conversation and predict who might need it in six months, and I’ll give up pretty quickly.

Recall 1.1 brought Team into the search tools I already used. Recall on its own searches locally by default. Install a compatible Team client separately, connect to the service and get access to a project. The same `recall search` can now find conversations your teammates shared. I didn’t want a single search to require a copy of everybody’s history on every laptop.

## How far does a search travel?

Here’s the setup I used in a load test. Suppose we can both access a project. I sync a session. You search from another computer. The two requests take different paths.

```team-architecture
My computer · Local index → Team client → Sync selected projects → Nginx
Your computer · Search → Team client ↔ Query and results ↔ Nginx
Nginx → Team replica A or B ↔ Shared PostgreSQL (sessions and search index)
```

What bothered me on the left was the cost of a conversation still in progress. After a thousand messages I reply “OK.” Should we send all thousand messages again?

Remembering the number 1,000 won’t do either. What if the tool edited a message halfway through? What if I branched off at message 800 to try something else?

The Team client keeps a checkpoint on my machine. For messages and tool events separately, it saves a count and a running digest that depends on both content and order. At the next sync it recalculates the digest for the part it already sent. If that matches, it can send just the new tail. The server checks the starting point too. If the histories diverge, we have to reconcile the full session. I’m happy to spend some CPU time on my laptop to avoid sending the same long conversation over and over.

That leaves an earlier question. Which sessions should we check in the first place? I later had the client read changes one project at a time, saving its place with the results of each complete page. If it gets interrupted, it knows where to pick up. I’ll come back to how Recall hands that page to another program in the post about extensions.

On the right, the words you type change which work the database can skip.

## Try searching for “timeout”

For an unusual error, an index can rule out most sessions straight away. But suppose you type “timeout.” Hundreds of repositories have timeouts. If you only need the most recent few results, why find every mention and then sort them all?

I separated the search index from the small set of timestamps and IDs needed for sorting. The service samples a few index entries from projects you can access to see how common your terms are.

For a rare combination, start with the term that turned up least often in the sample. For a common one, start with recent sessions. Order those few small columns, then check the index for matches. If we run out of candidates before we fill a page and there might be more, fall back to the index. Guessing wrong in the sample costs us extra work.

Even then, all we have are candidates. Team looks up terms using hashes made with a separate key for each project. The service still has to fetch the candidates in batches, decrypt the content and check the actual text before it can show you the matching lines.

That’s worth knowing before you connect. A lookup can send terms, repository IDs or file paths to the team service. Team message results can also fall outside the project and time range you chose for local results.

## The 26 reads that missed

I spread 600,000 synthetic sessions across 500 repositories. Half went into the busiest 20. Five groups of 100 simulated members took turns every 30 seconds. Between them they did 10 reads per second while new messages were syncing.

I started the clock when each request was due. That includes queueing, starting the client and parsing the complete response. Here’s the 95th percentile (p95) for each group. For example, 95% of exact searches in the first group finished within 149 ms.

| Action | Access to 44 repos | Access to 500 repos |
| --- | --- | --- |
| Exact search | 149 ms | 157 ms |
| Common term | 260 ms | 312 ms |
| Open a session | 99 ms | 104 ms |

Across all reads, the figure was 188 ms, comfortably inside my 300 ms target. That one number would have hidden the middle row. For a common term, the group with broader access waited an extra 52 ms, putting them at 312 ms.

I ran a local build of Recall and two Team replicas on one Mac. I’d planned on 24 hours and stopped early at 10 hours and 10 minutes. All 366,000 reads passed their result checks. An exact search had to find the expected session. A common term had to find at least one team result. We still hadn’t tested 500 people searching simultaneously over a production network.

Then I tried something else. In that build, if you weren’t running the background service, searching could kick off a sync when it was due. A lot of people starting work together could all start syncing at once.

I tried staggering those starts by up to five seconds. Across two sets of 12,000 reads each, misses dropped from 57 to 26. Teammates had to wait longer to see updates. All 26 remaining misses came in one 30-second burst of 3,000 reads, with 90 people due to sync at the start. Nine common-term searches still showed results. Every one of those results came from the local machine.

Those nine bother me most. You see a few results, read them and close the window. How would you know a teammate had one more?

I’ve since taken automatic sync out of the search path. Uploads go through the background service or a manual sync. I also had a very ordinary reason for wanting that separation. Looking something up shouldn’t cause my computer to upload conversations.

We didn’t establish the cause of those 26 misses. I’d need to run the same load again before saying they’re gone.

## What if I change my mind?

I got picky about a small detail. An early design put retraction under the Team commands. I had the conversation right in front of me. Why go looking for a team management command?

That’s how we got `recall session retract`. I can still read the conversation on my own machine after I retract it.

What if I’m offline when I do that?

In 1.2, Recall can record my request offline and keep that conversation out of future Team uploads from this computer. When I can reach the service again, I can sync with the original account to retry the request.

A cheerful “Deleted” at that first step might put my mind at ease while you can still find the conversation. I need confirmation from the service before I can say that Team deleted the copies it tracks. And if someone pasted a few lines elsewhere, Recall can’t take those back.

## What one session couldn’t tell me

If I’d just taken over the project and found your notes about running out of memory when you read everything at once, I’d probably leave the batches alone.

Suppose I keep looking and find that three of you had tried it. One ran out of memory. One hit a network limit. The third actually got it working. Now I want to know how much data that last person used, which version they ran and how close their setup was to mine.

One conversation can spare me a dead end. With several side by side, I can start to see the conditions under which a piece of received wisdom holds. The failures and that one odd exception are often the first things to go when we write a summary.

That’s why I’m building Team. I want to get this part right first. Bring together the sessions people agree to share, across tools and across people, and make it possible to check the original words.

Six months later, if you find my old conversation, here’s the question I’d love you to ask me.

> That limit you ran into last time is gone. Want to give it another shot?
