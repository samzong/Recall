# I decided to make Recall a little smaller

In July, I started thinking seriously about extensions for Recall. First on my list of things to move out was Share, a feature I’d just built in June. Install Recall today and there it is, still in the box.

## I’d barely finished it

The `recall session share` command turns a conversation into a public web page. If all you want to do is search conversations on your computer, you might never use it. A separate package for the people who want it sounded reasonable.

I could already see what was coming. Someone would want to search in a browser. Someone else would want a daily chart of token usage. Honestly, I wanted to play with those things myself. If I added a command to Recall every time I wanted to try something, what would I be looking after a year from now?

Then again, here I was considering a whole extension system to save myself the trouble of maintaining a few features. Was I getting carried away?

In September, I went through what belonged in Recall and made a point of keeping Share in the core for the time being. In December, I [moved a batch of official extensions into their own repositories](https://github.com/recall-org/Recall/pull/462) so they could ship independently. Share stayed put.

Looking back, if you ask me whether I can pull an existing feature out of a program, the answer is usually yes. I get further with a different question. When the next person wants to build something, how much of the work will they have to do all over again?

## Say you want a year in review

How many weekends did you spend coding with AI this year? Which project used the most tokens? I bet we’d all draw that picture a little differently.

The work starts long before you draw anything. Where does Claude Code keep its records? What happens when Codex changes its file format? If you imported a conversation twice, how many times do you count it?

Recall already deals with those questions. Why make you go through all that again for a different view of your own data?

One tempting shortcut is to open the Recall database in SQLite and write a few lines of SQL. You’ll probably have a chart by dinner. I change a table a week later and your chart breaks. Worse, the chart still looks fine and the numbers are wrong.

Here’s the bargain I wanted. Recall Core reads the different tools’ records, merges copies, handles duplicates and maintains the index. If I change a SQLite table, that’s my problem. You get usage from `recall usage` or a stream of session records from `recall export`. As long as we’re on the same protocol version, I can’t quietly change what a field means.

We actually have that year in review now. It’s called [Recap](https://github.com/recall-org/recap). I like [one little bit of its code](https://github.com/recall-org/recap/blob/v0.3.0/src/collector/index.ts). It gets the list of local sessions and, in parallel, counts the records it reads from the export. If the numbers differ, perhaps because the index was updating, it asks you to try again. Imagine getting to the end of your year in review and finding out you’d missed six months.

For daily totals it asks for a year’s usage report. For the files you touched and the skills you used, it requests those fields from the export. It takes only previews of messages. The person drawing the picture gets to choose the data they need.

Recall is written in Rust. Recap is written in TypeScript. You can use Python, Go or any language that can launch a process and work with standard streams. And if a few lines of script do the job, you can stop there.

## How do I tell you something went missing?

A year-end report can read the data once. What if you’re building an app people open every morning?

Yesterday I had a conversation. Today I added two messages. Easy enough. I can send you the updated conversation. But what if I retracted it today?

I can stop sending it to you. You still have yesterday’s copy.

Now suppose your app received identical copies of a conversation from two computers. One computer retracts its copy. How many conversations can you still see?

There’s a [Python example you can run](https://github.com/recall-org/Recall/blob/v1.2.0/examples/consume.py) in the Recall 1.2 repository. It puts the same conversation in two temporary indexes. As it happens, the question in that conversation is “Why batch reads?”

| What the app receives | Conversations visible |
| --- | --- |
| The first copy | 1 conversation |
| The same copy again on retry | 1 conversation |
| A copy from the second index | 1 conversation |
| A retraction from the first index | 1 conversation |
| Removal of the copy from the second index | No conversations |

The second-to-last row is my favorite. One copy has to go. The other stays. If all I give your app is a conversation ID and the word “delete,” how do you know which copy I meant?

In 1.2 I kept two positions separate. One answers “Which projects changed while I was asleep?” The other answers “How much of that work have I finished?”

Suppose you read the old records first and start waiting for changes second. I send another message in the gap. Your app might sit there waiting until I say something else.

So I start with `recall export wait` to get a marker for the moment I started watching. Then I use `recall export --changes` to read one page at a time. I save the results of each page and my place in the stream together. Once I get an empty page, I wait using that first marker. If something changed in the meantime, I go around again.

What if my app crashes the moment it gets a notification? I heard about the change but never saved the data. Next time I pick up at the last position I saved. That’s why I didn’t want a single marker doing both jobs.

Each copy has a `copy_id` so you can tell which one to remove. Only your program knows where it put the summary it generated yesterday and how to rebuild it.

## “Can I have a copy?”

When I write a script for myself, I know what’s on my laptop. Getting a friend to set up the same runtime can take the rest of the evening.

I picked a fairly old-fashioned solution for `recall ext`. Ship an executable called `recall-<name>`. Recap even bundles the Node runtime. It’s a bigger download, and the author has to build for each OS and processor they support. My friend can install the package and run `recall recap`.

Suppose you have two versions of Recall installed. The newer one launches Recap. Recap goes looking for Recall and finds the old one. How did an option that just worked suddenly become an unknown argument?

By default, Recall puts its own path in `RECALL_BIN` when it launches an extension. Recap follows that path back. I like that one program can hand the other a path and spare them both the guesswork.

Authors release from their own repositories. The [catalog](https://github.com/recall-org/extensions) tells Recall where to download each build and how to verify it. Recall checks the archive, then runs the program to ask its name, version and minimum Recall version. The program already has your user permissions at install time. A checksum helps establish that the package hasn’t changed. You need to trust the author before you install it.

Here’s a detail I kept coming back to. Say you customize Recap and give your build to a colleague. Two months later I publish a new release in the catalog. Your colleague upgrades all their extensions. Do I get to replace your build?

That’s why installation records the source. Catalog packages follow the catalog. A local archive waits for you to supply another archive. When an old installation has no record of its source, I leave it alone until you choose one by reinstalling.

## Who starts it again tomorrow?

When you’re done looking at your year, you close the report. Team, from the last post, might need to sync on a day you never open a terminal.

Imagine every author learning about LaunchAgents on macOS, user services under systemd on Linux and Task Scheduler on Windows, then writing commands to start, stop and check each one. I’d probably give up on the second platform.

I put that work into `recall services`. Authors [declare a service](https://github.com/recall-org/Recall/blob/v1.2.0/docs/extensions.md#implement-service-version-1) and write a foreground process that reports when it’s ready. Recall handles registration with the operating system. Installation leaves automatic startup off. When you start a service it runs now and at future sign-ins. Stopping it cancels that registration and keeps the package and settings.

I also wanted to distinguish a running process from a finished job. Recall can check that the process reporting in has the ID the operating system gave it. Only Team knows if it can reach the server and how far the project sync got.

## What can I install today?

There are nine extensions in the public catalog as I write this.

To look back at your work, try [Recap](https://github.com/recall-org/recap) for a year in review, [Reflect](https://github.com/recall-org/recall-reflect) for recurring friction in sessions or [Calibrate](https://github.com/recall-org/recall-calibrate) for suggestions about assistant settings based on usage.

For the two-computer setup in my first post, [R2](https://github.com/recall-org/recall-r2) and [OpenDAL](https://github.com/recall-org/recall-opendal) connect Recall to storage. [PowerContext](https://github.com/recall-org/recall-powercontext) imports existing sessions into PowerContext. [Publish](https://github.com/recall-org/recall-publish) helps scrub sensitive data from exports for a dataset. Check the result yourself before publishing.

Some people want to collect their conversations. Others want to throw a few away and have a trash folder in case they change their mind. That’s [Delete](https://github.com/recall-org/recall-delete). If you want to write your own extension, install the example and try `recall probe` to see how Recall launches a separate program.

Thanks to [@zhexulong](https://github.com/zhexulong) for building Reflect and [wsl2-2004](https://github.com/recall-org/Recall/commit/4a7a561fa55e3f903afade3f80deff809d6e7b37) for its personal scope support. Thank you to [@delete-cloud](https://github.com/delete-cloud) for OpenDAL and [@nonlog](https://github.com/nonlog) for the work that lets Delete move sessions to the trash and bring them back.

In July I was still trying to work out how to pull Share out of Recall. What I like now is that you can draw a picture of your year and someone else can put a few sessions in the trash. Both of you can get started today. Neither of you has to wait for my next release.
