# Prometheon Language Packs

How to write, test and install a language for Prometheon. English is built into the app. Every other language is a **language pack**: two JSON files that anyone can write and the user installs.

## Who owns what

- **Prometheon's team owns the core app and this format. It does not own any language but English.** Languages belong to the people who translate them. Our own Spanish is a pack like anyone else's: it lives outside the core and gets no special treatment.
- **Nobody at Prometheon reviews a pack.** Before a pack is installed, the app says who translated it and that Prometheon did not check it. The user confirms, and can remove the pack at any time.
- **There is no catalog of packs and no marketplace now.** A pack is installed from a folder or a single file the user picks. Nothing is downloaded, and nothing updates by itself. Zip and tar archives are not read; they may come later.
- **The core finds packs in one place only:** the ones the user installed. The app never looks in a folder next to it, in a plugin, or on the network. A developer who keeps a pack beside the core installs it through the same public routes (§7).
- **A pack is data, never code.** It holds text. It cannot run anything, change a screen's layout or read a file.

> **Status.** This is the agreed format (D-092). The wire types are in `crates/flow-contracts/src/languages.rs` and the checks in `crates/flow-engine/src/language_pack.rs`. What a language pack shares with the other pack kinds (the core range, the compatibility states, the install record, the rules for file names and manifest texts) is in `crates/flow-contracts/src/extensions.rs` and `crates/flow-engine/src/extension_pack.rs`. The routes of §4 answer and `flow-daemon language check` runs (Line C step 2, C1): they are in `crates/flow-daemon/src/languages_routes.rs`, and the store of installed packs, shared with the other data pack kinds, in `crates/flow-daemon/src/pack_store.rs`. The language picker and install dialog live in Settings → Language (`packages/canvas/src/settings/LanguagePacksPanel.tsx`, C2).

## 1. What a pack is

A folder with two files:

```text
es/
├── prometheon-language.json     # the manifest: what the pack is and who wrote it
└── catalog.json                 # the catalog: message key → translated text
```

The same pack can be passed around as one file, `<tag>.prometheon-language-pack.json`, which holds both: `{ "manifest": { … }, "catalog": { … } }`. That file is the only "archive" form; there is no zip.

### 1.1 The manifest: `prometheon-language.json`

```json
{
  "schema_version": 1,
  "language": "es",
  "name": "Español",
  "english_name": "Spanish",
  "version": "1.0.0",
  "author": "Your name or group",
  "homepage": "https://example.org/prometheon-es",
  "license": "MIT",
  "core": { "min": "0.1.0", "max": "0.1.0" },
  "catalog": "catalog.json"
}
```

| Field | Required | Meaning |
| --- | --- | --- |
| `schema_version` | Yes | `1`. The pack format, raised only on a breaking change. |
| `language` | Yes | The language tag (§1.2). It is also the pack's folder name once installed. |
| `name` | Yes | The language named in itself (`Español`), as the language picker shows it. |
| `english_name` | No | The language named in English (`Spanish`). |
| `version` | Yes | The pack's own version, `MAJOR.MINOR.PATCH`. |
| `author` | Yes | Who translated it. Shown in the notice before install. Nobody checks it. |
| `homepage` | No | Where the pack lives. Shown as text; the app never opens or fetches it. |
| `license` | No | An SPDX license identifier. |
| `core.min` | Yes | The oldest core version the pack works with, `MAJOR.MINOR.PATCH`. |
| `core.max` | No | The newest core version the author checked the pack against. |
| `catalog` | Yes | The catalog's file name beside the manifest: a plain `.json` name of at most 64 characters, no folder. Not a name the core keeps for itself in a pack's folder, in any letter case: `install.json`, or anything that starts with `prometheon-`. Not a device name of Windows (`nul.json`, `con.json`). |

Each text field is at most 200 characters, and the manifest file at most 16 KiB. A field this list does not have is read past and is not installed (§4).

### 1.2 The language tag

A tag is `language[-Script][-REGION]` in its usual case: `es`, `pt-BR`, `es-419`, `zh-Hans`, `zh-Hans-CN`. The language is two or three lowercase letters, the script four letters with the first one capital, the region two capitals or three digits. Nothing else is accepted, and `en` is taken: English cannot be replaced by a pack.

Four language codes are device names on Windows, where a folder named so is not an ordinary folder: `con`, `prn`, `aux` and `nul`. A pack for one of them names its region or script (`nul-ID`); the bare code is refused.

One pack is one tag. `es` and `es-MX` are two packs that know nothing of each other; a regional pack holds every message it wants shown, not only the ones that differ.

### 1.3 The catalog

A flat JSON object from message key to text:

```json
{
  "language.label": "Idioma",
  "language.changed": "La aplicación ahora habla {language}.",
  "home.activity.day.cards.one": "{day}: {n} tarjeta entregada",
  "home.activity.day.cards.other": "{day}: {n} tarjetas entregadas"
}
```

- **Keys** are the keys of the English catalog. A key is 1 to 120 of `A-Z a-z 0-9 . _ -`. When a file holds the same key twice, the last one counts, and only it is checked and installed.
- **Messages** are plain text, at most 4,000 characters. They are drawn as text: no HTML, no markdown. A line break and a tab are allowed; no other control character is.
- **Placeholders.** `{name}` marks a value the app fills in. A translation must hold exactly the placeholders of the English message: the same names, each as many times. Their order is free.
- **Plurals.** There is no plural syntax. Where English needs two forms the app has two keys (`….one` and `….other`) and picks by count. Translate both; a language with more forms words its `other` message so it reads right for any count.
- **Dates, numbers and durations** are written by the app from the language tag and the user's regional settings. A pack does not format them.

The catalog file is at most 2 MiB and 20,000 keys. (The English catalog is about a third of a megabyte and 6,000 keys.)

## 2. Where the English keys come from

English is typed source in the core (`packages/ui/src/i18n/en.ts`), so a wrong key in the app is a compile error. The core exports it as data:

```sh
node scripts/export-english-catalog.mjs            # writes definitions/languages/en.json
node scripts/export-english-catalog.mjs --check    # exits 1 when the file is stale
```

`definitions/languages/en.json` is the one list of English keys and messages. It has the catalog's own shape (a flat map, keys in order), so:

- the daemon checks every pack against it;
- a translator starts a pack by copying it to `catalog.json` and translating the values;
- a pack's repository keeps a copy of the `en.json` of the core version it was checked against, and tests itself with it (§5).

The file changes with the core: each core version can add, drop or reword messages. That is why a pack names the core versions it fits.

## 3. What is checked

The checks run when a pack is previewed, when it is installed, and again on every read of an installed pack (so they are right after the core was updated). They are pure functions in `flow-engine`, the same ones `language check` runs.

A pack is **refused**, and nothing is written, only for what makes it unsafe or unreadable:

| Code | When |
| --- | --- |
| `unreadable` | A file is missing, is a link, is not a regular file (a FIFO or a device is refused without waiting on it), or is not JSON of the right shape, or the path given is not absolute. A file is opened first and checked as opened, and a folder's files are opened inside the folder that was checked, so nothing swapped in between is read. |
| `unsafe_tag` | The tag is not `language[-Script][-REGION]` in its usual case, or it is a device name of Windows (§1.2). |
| `builtin_language` | The tag is `en`. |
| `unsupported_schema_version` | A pack format this core does not read. |
| `invalid_manifest` | A manifest field is empty, too long or not in its form; the field is named. This is also the answer to a `catalog` name the core keeps for itself (§1.1). |
| `needs_newer_core` | The core is older than `core.min`. The preview still answers, with this as its compatibility, so the user reads which core the pack needs; the install is refused. |
| `manifest_too_large`, `catalog_too_large`, `pack_file_too_large`, `too_many_keys` | A size cap is passed. A single-file pack is at most 3 MiB, measured in its compact JSON form whether it comes as a file or inline; a file, like a request body, more than 16 KiB over that is refused before it is read whole. |
| `invalid_key` | A key is not a message key. |
| `message_too_long`, `control_character` | A message breaks its bounds; the key is named. |
| `secret_found` | A manifest value, a message or a message key looks like a credential (`definitions/secret-patterns.json`, the same scan as every imported definition). Every value of the manifest and every key and message of the catalog is scanned, whether the core knows the key or not, because all of them are installed. The answer names the manifest field or the message key. A key that itself looks like a credential is named by its place in key order (`key #12`), never repeated. |
| `nothing_to_use` | No message of the pack is one this core can use. |
| `notice_not_confirmed` | The install did not confirm the notice, or the pack changed since it was shown. |
| `already_installed`, `not_installed`, `too_many_packs` | The install or removal does not fit what is installed (at most 64 packs). |

Everything else is **reported** and the pack is installed. Each reported key simply reads in English:

| In the report | Meaning | What the user sees |
| --- | --- | --- |
| `missing` | An English key the pack does not hold, or holds blank. | English for that message. |
| `unknown` | A key of the pack the core does not have (dropped or renamed since). | Nothing: it is ignored. |
| `mismatched` | A translation whose placeholders differ from the English message's. | English for that message. |
| `translated` | A message the core uses. | The translation. |

So a pack is never "broken" by a core update. It gets a few more English messages, and the report says which.

**Compatibility** comes from `core`:

- inside the range: `compatible`;
- core newer than `core.max`: `outdated`. The pack still works and the picker says it was written for an older version;
- core older than `core.min`: `needs_newer_core`. The pack cannot be installed, and an installed one cannot be chosen.

A core between two releases (`0.3.0-rc.1`) counts as the release it leads to (`0.3.0`). A manifest writes plain `MAJOR.MINOR.PATCH`.

## 4. Installing and removing

1. The user picks a pack folder or a single-file pack in **Settings → Language**.
2. The app shows the **notice**: the language, the pack's version, its author, that it was translated by that author and not reviewed by Prometheon, and the report (how many messages are translated, how many stay in English). Nothing is written yet.
3. The user confirms. The core writes the pack into `{FLOW_DATA_DIR}/languages/<tag>/`: the manifest, the catalog and `install.json`. That folder is app-level configuration: a pack is not part of any project.
4. The language appears in the picker under its own name. Picking it switches the app at once; the choice is the user's language preference, `locale.language`, stored as the tag.
5. Removing a pack deletes its folder. If it was the chosen language, the app reads in English again. The saved tag is kept: installing the pack again brings the language back without asking.

**What is installed is what was checked, never the source's own bytes.** The core does not copy the pack's files. It reads them, checks the manifest and the catalog, and writes both again from what it read, as plain indented JSON with the catalog's keys in order. So:

- a manifest field the core does not know is not installed;
- of two equal keys only the last, the one that was checked, is installed;
- the notice's hash, the secret scan and the installed files all speak of the same content.

`install.json` records when the pack was installed, the hash of the notice the user confirmed (`confirmed_notice_hash`) and the hash of the catalog as the core wrote it (`content_hash`). A read that finds another hash knows the files were changed by hand, checks them again, and lists the pack as unusable if they no longer pass.

Installing a pack whose tag is already installed replaces it, after the same notice, when the request says `replace`. The preview says so beforehand: `replaces_version` names the installed version, and `unchanged` is true when the installed files already hold this very content. The comparison reads the installed files, not their record, so an install damaged by hand is never `unchanged` and installing again repairs it. Installing content that is already installed changes nothing and answers `200` instead of `201`. An installed pack whose manifest no longer passes its checks (edited by hand, or written by a newer core in another format) is replaced without `replace`, and its version is not repeated.

**A pack is whole or absent.** The core writes a pack into a staged folder beside the packs and renames it into place; a pack it replaces is moved aside first and deleted after. If the daemon stops in the middle, its next start (and every later install or removal) puts the folder back as it was: the pack being replaced comes back when its replacement never arrived, and no staged or half-removed folder is left.

**The saved language is a tag, not a list the core knows.** `locale.language` takes any tag of the shape of §1.2 (`en` for English). A tag whose pack is not installed, or cannot be used by this core, shows English, and the setting is kept.

Diagnostics lists the installed packs (tag, name, version, author, how much is translated, whether it is the active language), so a problem report shows when text that Prometheon did not write is on screen.

### Routes

| Route | Body → answer |
| --- | --- |
| `GET /api/languages` | → `LanguagesListResponse`: the core version, English, and the installed packs with their compatibility and report. A read: it changes nothing. |
| `POST /api/languages/preview` | `LanguagePackSource` → `LanguagePackPreview` (manifest, compatibility, report, notice, `replaces_version`, `unchanged`). Nothing is written. |
| `POST /api/languages` | `InstallLanguagePackRequest` (the source, `confirmed_notice_hash`, `replace`) → `201` `InstalledLanguagePack`, or `200` when the installed files already hold this very content (nothing is written). |
| `GET /api/languages/{tag}` | → `InstalledLanguagePack`. An installed pack with `unusable_reason` cannot be chosen, whatever its `compatibility` says; one in a format this core does not read lists as `unsupported_schema_version`. |
| `GET /api/languages/{tag}/catalog` | → `LanguageCatalogResponse`: only the messages the core uses, with a `messages_hash` the app keeps its copy by. That hash is of the served messages, not of the installed catalog: it also changes when a core update changes which messages are served. |
| `DELETE /api/languages/{tag}` | → `204`. |

A `LanguagePackSource` is `{ "kind": "folder", "path" }`, `{ "kind": "file", "path" }` or `{ "kind": "inline", "pack" }` (a single-file pack the app read itself, as in a browser). A `path` is absolute. The preview and install routes take a body of up to 3 MiB + 16 KiB: the cap of a single-file pack and room for the request around it.

A refusal is the one error envelope with `language_refusal: { "code": … }` (§3). Its status says whose it is:

- `404`: `not_installed`, no pack with that tag;
- `409`: `notice_not_confirmed`, `already_installed`, `too_many_packs`, the request does not fit what is installed (confirm the notice again, send `replace`, remove a pack);
- `413`: a body over the bound above, with `pack_file_too_large`;
- `422`: every other code, the pack itself.

The app lays the served messages over English, so a gap is always English and never a raw key.

## 5. Testing a pack

A pack's repository tests itself; the core's own tests know no language but English.

**With the core's command**:

```sh
flow-daemon language check ./es                     # the checks of §3 against this core's English
flow-daemon language check ./es --strict            # also fail on any missing, unknown or mismatched key
flow-daemon language check ./es --english ./en.json # against the en.json of another core version
```

It prints the compatibility line and the report, reads nothing but the files named, binds no port and never touches `FLOW_DATA_DIR`. `--english` changes the English keys the pack is checked against, not the core version its `core` range is read against; that file may be a link (to a core checkout's `definitions/languages/en.json`), unlike the pack's own files. Exit codes: `0` the pack passes, `1` it is refused (or, with `--strict`, incomplete), `2` bad usage.

**With a parity test of your own.** Keep the `en.json` of the core version you target next to the catalog, and check three things: every English key is translated, no key is unknown, and each message has the English message's placeholders.

```js
// parity.test.mjs: node --test
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const english = JSON.parse(readFileSync(new URL('./en.json', import.meta.url), 'utf8'));
const catalog = JSON.parse(readFileSync(new URL('./catalog.json', import.meta.url), 'utf8'));
const placeholders = (text) => [...text.matchAll(/\{(\w+)\}/gu)].map((m) => m[1]).sort();

test('the catalog matches English key for key', () => {
  assert.deepEqual(Object.keys(catalog).sort(), Object.keys(english).sort());
});

test('every message keeps the placeholders of the English one', () => {
  for (const [key, text] of Object.entries(catalog)) {
    assert.deepEqual(placeholders(text), placeholders(english[key] ?? ''), key);
  }
});
```

When a new core version ships, copy its `en.json` over yours, run the test, translate what it names, raise `core.max` and the pack's `version`.

## 6. What a pack cannot do

- **No code and no markup.** A message is text.
- **No English.** `en` is the core's.
- **No fallback chain between packs.** A gap falls back to English, not to another pack.
- **No plural rules, date formats or reading direction of its own.** The app decides those from the tag; a layout for right-to-left scripts is not built.
- **No automatic install or update.** The user picks every pack and every new version of it.
- **No archive.** A pack is a folder or the single file of §1. Zip and tar are not read.

## 7. Developing a pack next to the core

The app never reads a sibling folder, in development either. What a developer can do is install through the public routes without a screen, because everything an install needs comes from its preview:

1. `POST /api/languages/preview` with `{ "kind": "folder", "path": "<the pack folder>" }`.
2. If the answer says `unchanged`, stop: that content is installed already.
3. `POST /api/languages` with the same source, `confirmed_notice_hash` set to the preview's `notice.notice_hash`, and `replace: true` when the preview names a `replaces_version`.

Prometheon's own development setup does exactly this. The core's repository has a dev-only script, `scripts/dev/sync-extensions.mjs`, that installs the language packs, plugins and themes kept in folders beside the core into the **development** instance when it starts, and again when a folder changed. It is not part of the product and nothing in the app calls it. A script that confirms a notice does so for the developer who ran it, on an instance that developer already controls; the notice exists for people who install through the app.
