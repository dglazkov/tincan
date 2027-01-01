# Google

Calls from your server or tool to Google: signing in to Google Cloud, asking a Gemini model on Vertex AI, and asking
Gemini for a yes, a choice or a score.

## Build with it when

- **`google`:** Your Rust code calls any Google Cloud API, on Cloud Run or on this machine.
- **`vertex`:** Your server asks a model to write, read a picture, listen to speech, or turn text into numbers for
  search.
- **`decisions`:** You need an answer from a short list, with how sure the model is: is this spam, which aisle, how
  urgent. It writes no text, so there is nothing to parse.

## What it gives, and what of yours it replaces

- **`google`:** A token from wherever the code runs, kept and renewed ahead of time, and shared by all that wait. Each
  call has a deadline and a set number of tries, and no key goes out in clear text or into a log. An error says which
  kind it is: `is_timeout`, `is_network` or `is_unbuilt`, for a request that can't be built. It replaces a run of
  `gcloud auth print-access-token`, a token cache, a retry loop, and a downloaded service account key.
- **`vertex`:** One client with two calls. `generate_content` takes text, pictures and sound, and answers in text or in
  JSON of your schema. `embed_content` makes an embedding, for search by meaning. Each says the tokens that it used, and
  on Cloud Run is recorded for nerd. It replaces your own request structs, a Python or Node process that calls the
  model, and a Gemini key.
- **`decisions`:** Yes or no (`noul`), a choice (`choice`), or a score (`score`), as numbers. It replaces a prompt that
  says "answer with one word" and the code that parses it. With `ask_twice`, a slow first answer is raced by a second.
- **In tests, `vertex` and `decisions`:** Both replay saved answers from a server on this machine. That replaces a
  mock of the model.

## Take it

1. Run `nerd crux add google`. For either client, run `nerd crux add google telemetry vertex`, or `decisions` in its
   place.
2. Add each to your Cargo workspace's members and dependencies.
3. The project's own account on Cloud Run needs permission to call the API: Vertex AI User for a model. On this
   machine, it uses your `gcloud` sign-in, and there is nothing to set up.
4. Start from `vertex::Client::builder`, or from `decisions::Client::vertex`. For another API, take a token from
   `google::auth`, and send with `google::send_unary_bytes_with_retry`.
5. Delete the client, the cache and the key that it replaces.

## It isn't for

- **Records and files:** The library Store has clients for Firestore and Cloud Storage, and signs in by `google`
  itself.
- **Talking with a model aloud:** That's the library Live.
- **An answer word by word, tools that the model calls, or a picture or sound that it makes:** `vertex` has none of
  these. It answers each request whole, in text.
- **People who sign in to your page:** That's `auth`, of the library Server.
- **A model that isn't Google's.**
