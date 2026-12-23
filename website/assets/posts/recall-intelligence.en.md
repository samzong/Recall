# Recall NEXT: What is Recall Intelligence?

Now that AI agents write code as a matter of course, I’ve started to wonder whether Recall can do more than record what happened. Can it help us understand and improve how people and agents actually work together?

## If local Recall goes away, does Recall Intelligence still make sense?

I built Recall for a fairly simple reason. I used several coding tools. Each one saved its conversations in a different directory. After a while I couldn’t find the discussion I remembered, so I wanted an index I could search even when I was offline.

Lately I’ve been wondering what happens if I give Codex Cloud a job and close my laptop. By the time I get back, the code is ready and the sandbox is gone. Where does Recall look for that conversation?

I’ve spent a fair amount of time figuring out where each agent keeps its files on my computer. Now there might not even be a directory to look in.

My first instinct is to build a collector for cloud agents and take Recall to the cloud with them.

The service that assigns the work can keep track of attempts, model switches, and the pull request that came out of it. If it shares that history, I can use it directly. If all I see is the final pull request, ten copies of Recall on my laptop won’t tell me what happened along the way.

If I build a collector for cloud agents, I want it to read the records we have permission to access. Recall and other products can use them. Whoever assigns the work today can keep doing it. If the platform gives us those records directly, we can skip the collector too.

I realized I’d slipped an extra requirement into the question. Whatever came next, I’d assumed the local version of Recall had to stick around.

Even if it disappears, I still want to know one thing.

> A teammate spent two hours last week finding out that an approach wouldn’t work. How did I just spend another two hours learning the same thing with a different agent?

If I find my teammate’s conversation in time, I can save myself the trouble today. But if someone loses two hours to this on every new project, what could we change so the next person never even has to look it up?

My working name for that idea is Recall Intelligence.

Take software development. When several people take the same detour on different jobs, can we figure out why? That’s what I mean by studying how we work. Then we can try improving the development environment. Change one command in the project template and see if the next group still takes that detour.

Recall can already find the conversation. I still need to find out whether it can help with those next two steps.

## Once I’m in the room

Maybe this is only worth doing for a few years. Once agents can handle a job from start to finish, what will be left to study about working with them?

I expect programmers to be around for a long time. Even if I never write another line of code, someone has to talk to the customer we let down and tell them when we can fix it. An agent can draft that email. Can I keep the promise in it?

Sometimes I’m the one assisting the agent. It gives me a list of questions for another team. I go talk to them, come back, and type two words. “Go ahead.”

Judging by the conversation, I’ve got a pretty easy job.

The same thing can happen when I work with an agent on a talk, without writing a line of code.

Say I have half an hour to explain what a team can learn from past conversations. An agent and I spend days doing research and revising the slides. Two minutes into the talk, someone raises a hand.

> I’m happy for a teammate to look up how I debugged this. Are you going to use it to grade me?

I’d probably skip quite a few slides and spend some time on that question. If I don’t have an answer, every example I’ve prepared might give the audience one more reason to worry.

Even if the agent hears the question and spots a contradiction in my proposal, I still have to decide what I can promise. After the talk, I have to keep my word.

My conversation with the agent might end with “Slides updated.” The part of the talk that matters most has barely begun.

That’s one reason I think working with agents will be worth studying for a long time. Read the chat alone and you can miss the part where I go out, talk to people, make a decision, and answer for it.

## Why I wouldn’t wait for team memory to build Recall Intelligence

When I talk about Recall Team, I often get the same question. Once you’ve collected everyone’s conversations with AI, does team memory come next?

What worries me is that I might start taking that for granted too. What if I spent a year or two building a memory product, only to discover I could have started testing the idea I cared about the day I got those conversations?

I’d also sold memory short. I thought it meant writing down what tripped one person up so the next person could look it up. Would a company renew that subscription year after year?

Take a release check the team had special permission to skip last time. A teammate is about to skip it again when an agent retrieves the conditions for the exception and points out that they don’t apply this time. If that one reminder prevents an outage, I can see why a company would pay for memory.

But even if that reminder saved me once, I’d hesitate to make it a rule for every release across the company tomorrow.

If we had records of a hundred releases, I’d want to see the other ninety-nine too. How often was the check irrelevant? How often did everyone know to run it, only to find that the tool wouldn’t run in the environment they’d been given?

So there are two things I want from those hundred releases. Memory can change the next action. Analysis and evaluation can change the next decision. The advice that saved me once is exactly the rule I’d want to put to the test.

The two can proceed independently. Recall already exports conversations from the command line. With the user’s permission, people building memory tools can use those records. I want to try analysis and evaluation first.

There’s one detail I skipped. How did I count those hundred releases?

## Three agents hit the same error. How many times do I count it?

I give three agents the same job in three separate conversations. All three hit the same error. How much computing time did we waste? Count all three attempts. How many jobs did the error hold up? One.

When I built Recall, I worried about missing a conversation. Now that I want to analyze those conversations, I worry about counting the same job three times.

Other questions are harder. The ticket tells me what we planned to do. Git tells me what changed. Sometimes a few lines of conversation are the only record of what we tried along the way and why we gave up.

Take two pull requests in Recall. First came the [integration guide](https://github.com/recall-org/Recall/pull/542), then [incremental updates and removals](https://github.com/recall-org/Recall/pull/543). Did the second change fix an omission in the first, or did the requirements change? The two diffs alone can’t tell you. You need to go back to the day we wrote the guide and see what we agreed to deliver.

I especially distrust one way of judging how well an agent and I work together. How many times did I step in?

Take the release check again, but switch our roles. The agent tries to skip the check and I stop it once. Next time it ships without asking me. I never step in. By that measure, the day we cause an outage is the day we work best together.

Model switches are just as tricky. Suppose a cheap model explores the problem and hands only the hard cases to an expensive one. At the end of the month, the expensive one looks slower and fails more often. Which subscription would you cancel on the strength of that report?

So once I have permission, I want to trace one job from start to finish. Which tools did we use? Which conversations went with which pull request? How did we decide the result was good enough? If someone spoke to a customer and there’s no record of what they agreed on, I’ll ask. If I can’t find out, the answer stays unknown.

Things get interesting when I put a few of those jobs side by side.

Say several people set up services on different projects, each with a different model. How did every one of them end up correcting the same startup command by hand?

I’d open the project template. If the command is out of date, why write a rule reminding every agent to fix it? Why not change that one line in the template?

## I’d like to test the environment we give our agents

Does that fix it? I’d try the new template on a few projects we left out of the analysis. Do the services start on the first try?

Suppose I turn a recurring procedure into a Skill so the agent can follow it next time. I’d also try a few jobs that look similar but call for a different procedure. Can the agent tell the difference?

That’s what I like about teams building their own tests. We can use the jobs we struggled with to pick an agent. Say two agents both score 80. One excels at setting up new projects and the other at changing old code. I’ll spend most of next year breaking up a five-year-old system. Guess which subscription I’ll renew.

I’d pay for that comparison. With permission, strip out sensitive details and give both agents the same starting code in isolated environments. Check their work against the original requirements. Count the time people spend cleaning up, too.

But I’m even more interested in keeping the agent the same and testing what we’ve added to its environment.

Say a team writes 30 new rules based on past releases. We run the same 40 release tasks with and without the rules. The starting code, model, and tool versions stay the same. Here’s a hypothetical set of results.

| 40 tasks | Before | After |
| --- | --- | --- |
| Human correction | 12 | 5 |
| Valid action blocked | 1 | 6 |
| Passed acceptance | 34 | 33 |

With only the first row on a slide, the headline practically writes itself. Tasks needing human correction fell from 12 to 5. But valid actions got blocked on six tasks instead of one, and one fewer task passed. I wouldn’t roll out those 30 rules as a package.

Maybe someone used to catch a mistake halfway through a task and help the agent fix it. What if a rule now stops the task at step two, before anyone gets a chance to intervene? The totals can’t tell us. I’d pull up those six tasks where a rule blocked a valid action, inspect each one, then remove suspect rules in batches and run the comparison again.

If someone proposes bringing a rule back six months later, after we switch models, I want them to find those examples too. Try them again in the new environment. The problem that worried us might be gone.

## Would I share my own conversations?

Back to that question from the audience. If those were my failed attempts, would I let a colleague look them up?

Yes. If the team wants to study how we work, ask me separately.

As for ranking programmers with Recall Intelligence, I have no interest in building that.

Suppose I spend two days trying three approaches and rule out two bad ones for the team. At the end of the month I top the leaderboard for rework. Which conversations do you think I’ll share next month?

I’d probably end up with a beautiful, useless set of data.

There’s a more immediate problem, too. The engineering lead might buy the tool, but developers decide whether to share their false starts. The broken startup command is still in the template and the monthly report arrives right on time. Why should I keep supplying the data?

That’s why I still want to get search and handoffs right. If I switch agents today and take along what we tried and why we gave up, I can save those two hours today. What good is a report at the end of the month to me right now?

## What if the next model solves it in two months?

A team spends weeks studying conversations, writing a Skill, and testing it. Two months later a new model comes out and the original problem disappears. Were those weeks worth it?

I’d like Recall Intelligence to help me make a slightly deflating decision. Turn off the Skill we worked so hard on. Rerun the tasks we used to get wrong without it. If the new model handles them on its own and the Skill still blocks valid work, delete it.

I’d put Recall Intelligence itself through a similar test.

Start with one project where we have explicit permission to look back at 30 days of conversations, pull requests, and acceptance records. Find one problem the team hadn’t noticed and is willing to fix once they see the evidence. Then look at the next batch of similar tasks. Is the problem gone? Did we introduce a new one?

If the cloud platform the team already uses can uncover the same problem and help them reach the same decision, I can’t see why I’d ask them to install Recall too.

I’d love to look up that startup command one day and find that nobody’s mentioned it in a month.

I’d still have one more question.

> Did all the services we created last month start on the first try?
