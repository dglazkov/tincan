# Say what your project's products are

This part reads `products.json`, your project's list of its products, and says which product a page is of. Usage, speed,
feedback, errors and What's new each attach to it, and none of them needs another.

A project is what robots work on. A product is what a person opens and calls by one name, and a project has one or more:
Music Lab has Dawn, Dusk, Ignition and Jam. A product's name everywhere is `PROJECT/PRODUCT`, such as `synth-exp/dusk`, and
its second half is the `id` in this list. `nerd product view synth-exp/dusk` says all that nerd knows of Dusk.

nerd says what to do for a product, from naming it to telling people what's new in it: run `nerd guide products`, or
`nerd guide project products` where nerd has no such page yet. This guide says how crux's parts do it.

## Set it up

A new project has all of this already, with one product, `home`, its home page. Once the page has its real name, give the
product that `name`. Before its first release, you can change the `id` too, in each place where `src/main.rs` has it.

To add this to a project that has none of it:

1. Run `nerd crux update`, then `nerd crux add product`, beside the parts `server` and `telemetry`. The part's own tests need
   `telemetry`. Add `crux/product` to your workspace's members, and `product = { path = "crux/product" }` to its
   dependencies and your server's.
2. Write `products.json` at the repository's root, as **Write the list** says, with every product of the project in it. nerd
   reads it there, from main.
3. Read the list as the server starts, and attach the pieces that your project has, as **Attach each piece** says:

   ```rust
   const PRODUCTS: &str = include_str!("../../products.json");
   let products = product::read(PRODUCTS)?;
   ```

   Where the list is wrong, `read` says all that is wrong at once, a line each. Call it in a test too, so that a mistake
   stops there and not as the server starts.
4. List `products.json` in your server layer's `inputs` under `[package]` in `nerd.toml` (or copy it in a Dockerfile's
   build stage on older projects). Where `nerd.toml` has `ships`, put `products.json` in it.

## Write the list

This is Music Lab's, with Dusk's log on:

```json
{
  "products": [
    { "id": "dawn", "name": "Dawn", "page": "/", "signin": false },
    { "id": "dusk", "name": "Dusk", "page": "/dusk/", "signin": false, "log": true },
    { "id": "ignition", "name": "Ignition", "page": "/ignition/", "signin": false },
    { "id": "jam", "name": "Jam", "page": "/jam/", "signin": false }
  ]
}
```

The board shows the products in this order. A product has these, and nothing else. The first four are needed:

- **`id`:** The product's name within the project: lower-case letters, digits and dashes, 64 at most. Keep it once it's live.
  What was recorded of it, and its release log, go by it.
- **`name`:** What people call the product.
- **`page`:** The start of its pages' path, such as `/dusk/`. **Which product a page is of** says what that covers.
- **`signin`:** Whether the product asks for sign-in. `true` keeps its log private, and `false` makes it public. Read the
  code to find out, and don't guess.
- **`log`:** `true` where the product has a release log, and `false` where the log was turned off. Leave it out where the
  product has had no log yet.
- **`listed`:** `false` for a page that is no product, or that Dimitri removed. It stays in the file, and nothing shows it.
  Leave `listed` out for a product.
- **`held`:** The fields that Dimitri chose, such as `["log"]`. Each is one of `name`, `page`, `signin`, `log` and `listed`,
  and the product has that field.

### Which product a page is of

A page is of the product whose own `page` is the longest start of its path:

- **`/dusk/` has all that is under it:** `/dusk/`, `/dusk/library`, and `/dusk` too. It doesn't have `/duskier`.
- **`/` has every page that no other product has.** Where no product is at `/`, such a page is of none. What people do there
  counts for no product, and `nerd project status` says how many visits that was.
- **An entry with `"listed": false` takes its pages from every product.** Use it for a page of yours that isn't part of the
  product around it, such as a bench at `/bench.html`.

### Who changes the list

Robots keep the list, and Dimitri reads it.

- **You build a page that is a product of its own:** Add it to the list in the same commit. Don't ask, and don't
  announce it.
- **You change whether a product asks for sign-in:** Change `signin` in the same commit, and move the product to the other
  call in the server's code, as crux/releases/GUIDE.md says. The server doesn't start until the two agree.
- **You take a product away:** Take it off the list, with its log and its clips, unless it is held.
- **A task says that Dimitri chose something on the board:** Write what the task says, and put those fields in `held`.
  Where Dimitri removed a product, that is `"listed": false, "held": ["listed"]`.
- **A field is in `held`:** Leave it as it is, whatever the rules here say. Change it only in a task that Dimitri created
  for it. No check can tell who changed a field, so this one is yours to keep.
- **You write a release:** Change nothing in the list.

## Attach each piece

Take the pieces that your project has, in any order.

### Events, speed, feedback and errors

One layer around your router has every line that the server prints while it answers a request say its product. Put it on
last, once nerd's paths are in the router:

```rust
let app = server::router(site)
    .merge(telemetry::routes())
    .layer(telemetry::product(move |path| products.of(path)));
```

A line then ends with its product. This is a knob turned in Dusk:

```json
{"nerd":"event","name":"dusk.knob","visit":"9f86d081884c7d65","product":"dusk"}
```

That covers what a page sends to `/nerd/event` and `/nerd/feedback`, its page speed with it, and what your handlers print
with `telemetry::Event` and `telemetry::Error`. You change nothing in a page or a handler.

The layer goes by the page that a request is of:

- **A request for a page:** That page. Opening Dusk from a link in Dawn is Dusk's.
- **Any other request:** The page that it came from, by its `Referer`, where that is a page of your own site.
- **A request with no page to go by, such as another program's:** No product.

So watch for these:

- **A page with a policy for its referrer:** It must send the whole address to your own site, as browsers do unless told
  otherwise. `same-origin` and `strict-origin-when-cross-origin` do. With `no-referrer`, a page's lines have no product. With
  `origin` or `strict-origin`, they all count for the product at `/`.
- **Work that a handler hands on:** What `tokio::spawn` or `spawn_blocking` runs prints lines with no product, and so does the
  rest of a body that you send bit by bit. Print in the handler, once the work is back.
- **A page's own word:** A body that says a `product` is not believed. No page needs to send one.

A project whose one product is at `/` can leave the layer out: nerd counts all that says no product for that one.

### Usage

Give the list of what to count the project's products, in place of `usage::file(USAGE)`:

```rust
files.push(usage::of(USAGE, &products.ids(), |page| products.of(page))?.file());
```

The server then doesn't start where a count is of no product that the list has, or of two. `of` also gives the `script` and
its `hash`, for a page that has the script inline. The script that a page loads stays the same, byte for byte.

A count with a `page` is of that page's product, and says nothing more. One without a page says its product where the project
has several: `"product": "dawn"`. **Write the list** in crux/usage/GUIDE.md says it all.

### What's new

`releases::of` takes the text of the same list, and serves a log for each product whose `log` is true. Your code still names
each of those products, in `public` or in `private`: a log is open to anyone only where the list and the code agree.
crux/releases/GUIDE.md says how.

## Test it

Ask your own server, as a browser does, and read what it prints. `Referer` is the page, and its host is the one that you ask:

```sh
curl -s http://localhost:8080/nerd/event -H 'Referer: http://localhost:8080/dusk/' -d '{"name":"dusk.knob"}'
```

The server prints `{"nerd":"event","name":"dusk.knob","product":"dusk"}`. In a test, send that from a page of each product,
and one error.

Don't look for your own visit in `nerd product view`: the server keeps nothing that a robot's Chrome sends.
