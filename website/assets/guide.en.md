# Find your first conversation

Use a filename or an error message to find a conversation your coding tool saved on this computer.

## Install Recall

To install Recall with Homebrew, run this command in your terminal.

```sh
brew install samzong/tap/recall
```

You can also [download the stable release](https://github.com/samzong/Recall/releases/latest) from GitHub for macOS, Linux, or Windows. Extract the archive. Put the executable in a directory on your `PATH`.

Before you switch from 1.1.0 to 1.2, [back up your index](https://github.com/samzong/Recall#back-up-and-restore-the-index). Even `recall info` can upgrade it. Version 1.1.0 cannot open the upgraded index.

## Search and open a conversation

Open a terminal in your project directory. Run this command to start Recall. It indexes local sessions in the background.

```sh
recall
```

Local search works offline. If you installed the Recall Team client separately, the terminal interface can send search terms and a repository identifier to Team.

Type a filename or a distinctive word from the error message. Press ↑ or ↓ to preview a match. Press Enter to read the original messages.

## No results?

Wait for the first sync to finish. Inside a Git repository, Recall initially shows only local results from that project.

To search across projects, press Ctrl+F, then `c`, then Esc to clear all filters. Look for `P:[All projects]`. Try a word from a recent conversation.

If you still see no results, run `recall info` in another terminal. Check the session counts and the sync time range. If your tool shows zero sessions, press Ctrl+P in Recall. Check that the tool is active and the sync time range includes the conversation.
