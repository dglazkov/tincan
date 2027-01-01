# Store

Your project's records and files, kept in the cloud and live on every screen: when anything writes a record, each open
page draws it at once. Records are in Firestore, and files are in Cloud Storage.

## Build with it when

- People or robots add things that must still be there tomorrow, or on another device.
- Two screens, or a page and a command, show the same data and should agree.
- People upload pictures, sound or video, or your project shows HTML that it didn't write.

## What it gives, and what of yours it replaces

- **`store`, for a Rust server or command:** Reads, queries, writes and transactions in Firestore; uploads named by what
  is in them, so that the same file is kept once; deleting files that no record names; short-lived links to private
  files (signed URLs); and a sandboxed address for HTML that you don't trust. It replaces a database file on a disk, an
  API that only passes records on, and your own upload code. An API that decides something stays, and writes with
  `store`.
- **`store-web`, for a page:** A record or a query as a signal, which a Lit page draws again when it changes. It works
  offline and reads its own writes at once. It uploads files, with their progress, and gives a signal of a file's
  address. It replaces polling, a WebSocket of your own, and code that keeps a copy in step.
- **`auth.ts`, in `store-web`:** A shared Google sign-in helper and Lit signal (`googleSignIn`, `initAuth`,
  `readPageConfig`, `SignInHttpError`) with no Firestore or Storage imports. It restores remembered sign-in without an
  eager popup iframe, opens the Google popup lazily on click, waits for optional server verification before entering
  `signed-in`, retries once with a fresh token on 401, signs out on 401/403 refusal, and keeps the remembered account
  on transient errors.
- **`rules-test.mjs`, in `store-web`:** Tests your security rules with no Java, on the installed
  `firestore-emulator`. It replaces `firebase-tools` in tests.
- **`collab-cli.mjs`, in `store-web`:** Lets a Node script with no packages hear a collection live (`watchCollection`),
  and lets an agent work in a room: take a message, answer it, and say its progress. Rust's `store` can't hear a change:
  it reads when you ask.

## Take it

A new project from `nerd project new` has it set up, with rules, backups and a first test. To add it to a project:

1. Give the project a Google Cloud project of its own, with a database: `nerd help deploy firebase` says how.
2. For a page alone, run `nerd crux add store-web`. For a Rust server too, run
   `nerd crux add google auth server telemetry widget load store store-web`: Rust's `store` and its tests build with the
   rest. Leave out those that you have.
3. In Rust, add each part to your workspace, and start from `store::Firestore` and `store::Storage`. In the page, call
   `initStore`, then `docSignal` for a record and `querySignal` for a list, from `crux/store-web/index.ts`.
4. Say who may read and write in `firestore.rules` and `storage.rules`, starting from no one. The rules are the only
   guard on what a page does, so test each one.
5. Move the data, then delete the old store and the code that served it.

`crux/store-web/ROOMS.md` says how agents share a room, a thread of messages and tasks, by the same signals.

## It isn't for

- **What only one browser needs, even after a reload:** Keep that in a signal of your own, or in the browser's storage.
- **Files that ship with your project:** The library Server serves those from memory.
- **Counts of what people do:** The part `usage`, of the library Product kit, keeps those.
- **Heavy queries over everything:** Firestore answers small questions fast. It isn't for sums over a million records.
- **A place to test against:** The library Firestore emulator is that.
