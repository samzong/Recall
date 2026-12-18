# Recall website

## Help visitors find a conversation

Write for someone who has used a coding assistant and has never used Recall.
The first useful result is a conversation they recognize on their own computer.
Keep the path from **Install guide** to that result short.

- Keep installation, the first search, and help for an empty result together at `#install`.
- Check commands and shortcuts against the released CLI and the matching source before you recommend them.
- State the search scope and any conditions that can send data off the computer.
- Use an isolated home directory and test fixtures for CLI checks. Never read a personal session index.
- Keep search text in the page. Do not send it to a server or put it in a URL.

## Maintain the site

Start at `index.html`. The browser loads HTML, CSS, JavaScript modules, and Markdown directly.
Keep this site independent of the Recall binary. Preserve the animated home page, the guide sidebar, and the interactive diagram.
Keep the English and Chinese versions equivalent. Use `ZH` and `EN` on the language switch.

Edit the English and Chinese files together. The guide loads `assets/guide.{en,zh}.md`
first, followed by `assets/guide-extensions.{en,zh}.md` for extensions and app integration.
Use one level-one heading per page and level-two headings for steps.
Keep the pages in the order of `book` in `assets/recall.js`.
When you add a page, add its route and both labels in the same change.
Keep Features and Guide in the header and the mobile menu. Render Markdown without a source viewer.

Keep the blog archive and article layouts in `assets/journal.js` and `assets/journal.css`.
An empty `posts` list hides the blog and disables its routes.
Only register articles that the author approves for publication.
For each article, add `assets/posts/<id>.en.md` and `assets/posts/<id>.zh.md`.
Choose a unique ID and an existing topic. Add both to `posts` after both files exist.
The first entry makes the blog visible. Do not publish placeholders or private conversations.

## Verify changes

Update `llms.txt` when public content changes. Keep research files and preview metadata out of the website package.
Run these commands from this directory. Reuse a running preview when available.

```sh
blueprint check . --rendered --json
blueprint preview .
```

Open the preview on desktop and mobile.
Follow **Install guide** from `#home-1`. Check that the last guide page links back to **Command reference**.
Open `#home-1/command` and `#home-1/commands`. Both should reach the same copyable commands.
Switch agents and check the search recording. Visit all nine feature tabs and press `m` in Usage to cycle through the reports.
Check both languages, light and dark themes, and keyboard navigation.
Check that old links open a usable page without requests for deleted files.
