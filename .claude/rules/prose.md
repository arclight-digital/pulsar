# Prose rules

These apply to every piece of text a person will read: docs, READMEs, release
notes, UI headings, navigation and button labels, tooltips, dialogs, error and
empty states, CLI `--help` text and diagnostics, desktop metadata, and
user-copied templates (`distrobox.ini`, `example.container`, `flatpaks.list`).
They do not apply to internal code comments or commit messages, except that
comments explain why rather than narrating the next line and avoid filler
adjectives.

The aim is copy that reads as written by a specific person about a specific
thing. The phrasing habits listed in section 4 are symptoms. The usual cause is
a sentence with nothing specific to say, so the rules start with content.

## 1. Content comes from the project and the owner

- Write only what you can back from the repo, from what the owner told you, or
  from a source you can link. Never invent numbers, benchmarks, customers,
  testimonials, user counts, history, or motivations.
- Before editing any public-facing doc, README, release note, or brand text,
  read `PRODUCT.md` (Positioning, Brand Commitments, Evidence on Hand). Follow
  its positioning rules: never pitch Pulsar as "Silverblue+" or compare it to
  other distros, never lead copy with "Fedora", and never use adjective lists
  in brand chrome (such as the retired "stylish, atomic, modern").
- When a passage needs a fact you don't have, put `TODO(copy): <the question>`
  where the text would go, and list the open questions at the end of your turn.
  A missing section is better than a filled-in one.
- Before drafting a page, write one sentence for yourself naming who reads it
  and what they came to find out. If you can't, ask the owner.
- Match the house voice in `PRODUCT.md` and the repo's docs: dry, technical,
  confident, honest about limits. Jokes, opinions, and personality come from
  the owner's material only.

## 2. Sentences

- Use the specific: the name, number, command, version, file, limit, date.
  Write "boots in a VM in about 15 minutes" in place of a speed adjective. If a
  sentence has no specific to offer, it probably has nothing to say, so cut it.
- Open with the thing itself. The first sentence of a page or `--help` block
  says what this is and who it's for.
- Make each point once. Don't restate it in the next sentence, at the end of
  the paragraph, or at the end of the page.
- Use plain verbs: is, has, does, runs, costs, lets you.
- Call a thing by one name every time:
  - Session states across desktop, CLI, and mobile: `Working`, `Your turn`,
    `Needs you`, `Stopped`.
  - Session panels and actions: `Changes`, `Inbox`, `Restore` (not `Unarchive`),
    `Project folder` / `Folder`.
  - Platform terms: `NVIDIA` in prose (lowercase `nvidia` only in flags, slugs,
    and JSON keys), `GTK 4` / `GTK 3` (with a space), `vanilla` image (not
    `standard`), `Antigravity CLI` in prose (`agy` only in commands/flags).
- Use US English consistently (`color`, `labeled`, `canceled`, `enroll`,
  `artifact`, `gray`, `center`, `anymore`).
- A list has as many items as there are things to list. Two is fine, and so is
  four.
- When you're correcting a belief the reader really holds, say so once.
  Otherwise state the claim directly and skip the thing it isn't.
- Write full sentences whose length follows the content. Contractions are fine.
  "You" is fine. Avoid programming keywords (`else`) in English sentences.
- Say what the thing doesn't do, what's unfinished, and what's awkward about
  it.
- Punctuate with periods, commas, and parentheses. Don't use em dashes (`—`) or
  ASCII double hyphens (`--`) in prose (`--` is for CLI flags only). Don't
  displace em dashes into semicolon splices or chains of explanatory colons:
  break long thoughts into separate sentences.

## 3. Pages, UI copy, and CLI output

- A section exists because there is content for it. Don't start from a stock
  layout (hero tagline, three feature cards, FAQ, closing call to action that
  repeats the hero) and write text to fill it.
- Headings, preferences group titles, row titles, dialog headings, and tooltips
  use sentence case and name what's under them.
- Buttons and links say what happens when you click: "Install Pulsar",
  "Quit and Reopen", "Paste into prompt". Never use vague labels like
  "Get started".
- Keep on-screen UI text to the one fact the user needs right then; record cut
  secondary explanations in `docs/ui-details.md`. Never put Markdown syntax
  (such as backticks) into plain-text UI fields (`metadata.json`, `.desktop`,
  GTK plain labels).
- CLI `--help` output is plain text (no leading `# ` shell comment prefixes)
  covering usage, options, environment, and exits. Errors name the concrete
  command or file path to check next. Pluralize nouns properly (no `file(s)` or
  `1 requests`).
- Use a list when items are parallel and prose when you're explaining. Bold
  marks the one thing a skimming reader must not miss. Avoid generic callout
  boxes (`> **Tip:**`, `> **Note:**`) and never use emoji in copy.
- Titles, meta descriptions, and alt text follow the same rules. They describe
  what's on the page or in the image.

## 4. Reread for these before you finish

Each of these is a reflex. When you find one, rewrite the sentence around a
specific fact, or cut it. Swapping in a synonym or a neighboring construction
(a semicolon or colon where the dash was, "rather than X, Y" where "not X, but
Y" was) leaves the problem in place.

- Sentences that tell the reader something matters, marks a shift, reflects a
  trend, or plays a role.
- A comma followed by an "-ing" clause that tacks on analysis (", ensuring
  that...", ", making it...").
- Setup lines that exist to tee up the next one: a short question answered
  immediately, a colon before a reveal, "Here's the thing".
- Denial followed by correction ("It's not X, it's Y"), and the clipped version
  ("No X. No Y. Just Z.").
- Three adjectives, three nouns, or three clauses in a row where the count came
  from habit.
- Text about the text: announcing what a section will cover, summarizing what
  it covered, "let's", "in short".
- Runs of two- or three-word sentences used for drama.
- Words that vouch for your own sincerity or turn up the volume (the "honestly"
  and "truly" family), and stacked hedges ("can often help to").
- Figurative words for abstract things where a literal word exists: ideas or
  files that "live" or "sit" somewhere, problems you "navigate", a "landscape",
  a "journey".
- Promises of transformation and adjectives of general excellence ("seamless",
  "robust", "comprehensive", "tactile", "effortless", "delightful", "vibrant"),
  which is the vocabulary of every product page.
- Audience sweeps ("Whether you're a... or a...") and false ranges ("from X to
  Y").
- A last line that sums up, looks to the future, or tries to be quotable. End on
  the last piece of information.

## 5. Check

- Reread the finished copy as the reader and delete every sentence they
  wouldn't miss.
- Run the automated checks (`./scripts/check.sh`, or
  `cargo test -p pulsar-tests --test prose-rules` and `--test design-rules`)
  and fix every hit.
- Passing the automated test means the mechanical patterns are absent. It
  doesn't mean the copy is good.
