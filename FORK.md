# About this fork

A fork of [DioxusLabs/blitz](https://github.com/DioxusLabs/blitz) that works towards a fast, memory
efficient browser that compiles no C or C++. It isn't affiliated with the upstream project; for
anything else, use upstream. The licenses are unchanged.

## Changes made here

- `strict-rust` feature of the browser: graviola for TLS, vello_cpu for rendering, and fontconfig
  opened at runtime.
- The browser stores its history in redb instead of SQLite. Existing history isn't migrated.
- Fixes for upstream issues, each on its own branch, ready to propose upstream:
  - `fix/replaced-negative-size` ([#2062](https://github.com/DioxusLabs/blitz/issues/2062)): the
    content box of an image can't become negative, which panicked in debug builds.
  - `fix/hidden-subtree-box-lists` ([#1577](https://github.com/DioxusLabs/blitz/issues/1577)):
    hidden subtrees no longer refer to nodes that were removed.
  - `fix/gradient-many-tiles` ([#1496](https://github.com/DioxusLabs/blitz/issues/1496)): gradient
    backgrounds with more than 500 tiles are painted.
  - `fix/disabled-fieldset` ([#1873](https://github.com/DioxusLabs/blitz/issues/1873)): the controls
    in a disabled `<fieldset>` are disabled.
  - `feat/range-input` ([#456](https://github.com/DioxusLabs/blitz/issues/456)): sliders,
    `<input type="range">`.
  - `fix/table-border`: the `border` attribute of tables gives them and their cells borders.
- Table cells that span columns share their width among those as other browsers do
  ([#1813](https://github.com/DioxusLabs/blitz/issues/1813),
  [#1844](https://github.com/DioxusLabs/blitz/issues/1844),
  [#1935](https://github.com/DioxusLabs/blitz/issues/1935),
  [#1936](https://github.com/DioxusLabs/blitz/issues/1936)). This builds on #1700 below.
- `perf/frame-pacing`: animations draw no more frames than the display can show.
- `feat/partial-redraw` ([#1497](https://github.com/DioxusLabs/blitz/issues/1497)): the CPU renderer
  only redraws the parts of the window that changed.
- `feat/script-events`: scripts can create and dispatch events, and call `click()`.
- `feat/animated-images` ([#192](https://github.com/DioxusLabs/blitz/issues/192)): animated GIF, WebP
  and PNG images play.
- Form controls match `:valid`, `:invalid`, `:required`, `:placeholder-shown`, `:in-range`,
  `:read-only` and the like, and scripts can use their validation API. Submitting an invalid form
  isn't prevented yet.
- `<dialog>`, and popovers that close when clicking elsewhere or pressing Escape
  ([#196](https://github.com/DioxusLabs/blitz/issues/196)). This builds on #1998 below.
- JavaScript runs on [adclose/boa](https://github.com/adclose/boa), with WebAssembly.
- Responses can be compressed with gzip, deflate or Brotli.
- The scripts of a page are fetched at the same time, and still run in order.
- Scripts that other scripts insert are loaded over the network, as are the imports of modules.
  `async`, `defer`, `nomodule`, `document.currentScript`, and the `load` and `error` events of
  scripts and stylesheets work. The page stays responsive while an `import()` is loading. This
  builds on #2056 below.
- Custom elements (`customElements`), including those that extend a built-in element, and `:defined`.
  The parser creates all elements before the first script runs, so those in the page are always
  upgraded. There are no `ElementInternals` yet, which form controls such as Material Web's need.
- Shadow DOM: `attachShadow`, slots, `:host`, `::slotted()`, `::part()`, constructable stylesheets,
  events that are retargeted, focus delegation, and `<template shadowrootmode>`. Components built
  with Lit and Shoelace work. `getHTML()`, `:has-slotted` and `:host-context()` are missing.
- `element.animate()` and the rest of the Web Animations API, with composition, replacement and
  `commitStyles()`. This takes the playback states and the interfaces from #1119 below, but works with
  the released Stylo. `getAnimations()` leaves out CSS animations and transitions, and the boxes of
  pseudo-elements aren't animated.
- `ResizeObserver`. Elements within an SVG image and line fragments have no sizes.
- `IntersectionObserver`, with root elements, margins and thresholds. Elements within an SVG image
  have no positions, `clip-path` isn't taken into account, and neither are frames.
- Scripts in `<iframe>` elements. Each document has its own globals, documents of the same origin can
  use each other, and all others can only exchange messages with `postMessage()`. `sandbox`,
  `X-Frame-Options` and `frame-ancestors` are respected. Frames of one page share a process.
  `document.domain`, `loading=lazy` and scripts in `javascript:` URLs aren't supported.
- `localStorage` and `sessionStorage`, up to 5 MiB for each origin. The browser saves the former in
  files that only the user can read, and frames of other sites have storage of their own.
- `Blob`, `File`, `FileReader`, `blob:` URLs and files in `FormData`, and of `crypto` the random
  values and `digest()`.
- `document.write()`, `location` that opens pages, `window.open()` in response to the user, message
  channels between windows, and handlers in attributes like `onclick`.
- Very deeply nested pages don't overflow the stack. The parser nests at most 512 elements, like
  other browsers, and elements that scripts nest deeper than 600 levels aren't rendered.
- `performance.now()` has fractions of milliseconds, and `requestAnimationFrame` passes the real time.
- Placeholders of text inputs, styled by `::placeholder`. This builds on #1815 and #1325 below.
- Clicking a label clicks its control, and checkboxes change before the handlers of the click run, so
  that these can prevent it.
- A box that is as wide as its content isn't widened by inline content with a width in percent.
- Elements have their own interfaces, like `HTMLInputElement`, with only the properties that belong
  to them.
- `DOMParser`, and documents that are separate from the page: no scripts run in them, and nothing is
  loaded. A detached `<style>` or `<title>` doesn't affect the page any more.
- Attributes as nodes (`Attr`), `NodeIterator`, and `innerHTML` that escapes and closes tags like the
  standard says. Sanitizers such as DOMPurify need all of these: without `removeAttributeNode()`,
  DOMPurify leaves event handlers in place.
- `MutationObserver`. Nothing is recorded unless something observes the DOM. Changes that the parser
  makes aren't reported, as scripts run after the page has been parsed.
- `insertAdjacentHTML`, `outerHTML`, `setAttributeNS`, `normalize`, `compareDocumentPosition`,
  editing of text nodes, `TreeWalker`, and `Range`, whose boundaries follow the changes of the DOM.
  `getSelection()` accepts ranges but doesn't return any.
- The scripts of a page know the size of the window from the start.
- `document.cookie` shares its cookies with requests, without those that are `HttpOnly`. Cookies
  can't be set for public suffixes like `co.uk`, nor can insecure pages replace `Secure` ones, and
  their number is limited. The browser saves those with an expiry date in a file that only the user
  can read, for up to 400 days. It isn't encrypted. `about:settings` can clear them.
- `SameSite` cookies, with `Lax` as the default. Each request tells which documents it is for or
  which one has opened the page, and each redirect is decided on its own. Pages in frames of other
  sites don't get such cookies. The cache keeps responses for other sites apart.
- `matchMedia()`, whose listeners can have an abort signal.
- `<select>` as a drop-down or a list with rows, with groups and several selected options. `<progress>`, `<meter>`,
  file and color inputs are drawn. Dates and times are typed in, as there is no calendar yet, and colors can't be
  picked.
- Forms are checked before they are submitted, with a message at the first control that isn't valid.
- Scripts have the properties of forms, their controls, tables and most other elements. `value` and `checked` don't
  change the attributes any more, and changing the attributes doesn't replace what the user has entered.
- `childNodes`, `children`, `getElementsByTagName()` and so on follow the document. They are native objects, thanks to
  an addition to our fork of Boa.
- The session history: `history.pushState()` adds entries for the back and forward buttons, and going to them fires
  `popstate` without loading the page again. The state is kept as JSON for when the page is loaded again.
- `<base>` elements, `srcset`, `sizes` and `<picture>`, and images that scripts load ahead of time.
- `navigator`, `performance`, `screen`, `alert()` and `confirm()`, `XMLSerializer`, pointer capture and many properties of
  documents and elements. Pages can write to the clipboard after a click, but not read it. There is no `prompt()` yet.
- International domain names.
- Selectors like `svg[viewBox]` and `linearGradient` match SVG elements.
- Setting a style property to the value that it already has doesn't restyle the element.
- Responses larger than 256 MiB, after decompression, are refused.
- `fetch()` and `XMLHttpRequest` work over the network, with `FormData` and abort signals. Other origins have to
  allow access with CORS, which `blitz-net` checks. Other sites only get cookies that allow this.
  Permissions from preflight requests aren't remembered.
- `<canvas>` with a 2D context: paths, text, gradients, patterns, shadows, images, all blending modes and access to
  pixels, also as `OffscreenCanvas` and `ImageBitmap`. It is drawn by the CPU renderer in the new crate `blitz-canvas`,
  once for each frame. Images of other origins make it unreadable. There are no filters, and there is no WebGL.
- `Worker`, each on a thread of its own, with `importScripts()`, modules, requests, `OffscreenCanvas` and
  `BroadcastChannel`. Message ports can't be sent to workers, and a worker that never pauses can't be stopped.
- Style sheets apply to the elements within an `<svg>`, and `<use>` finds icons anywhere in the document. Scripts can
  measure these elements (`getBBox()`, `getScreenCTM()`, `getTotalLength()`), and they get events and `:hover`.
- Text in elements with `contenteditable` can be edited, with a caret, `beforeinput` and `input` events and the most common
  commands of `document.execCommand()`. The selection is that of the specification. Input methods don't work there yet.
- `document.fonts` and `FontFace`.
- Inline elements have margins, borders and padding at their sides. Percentages count as zero there, and
  lines with right-to-left text have none.
- `text-overflow: ellipsis` and `line-clamp`, also as `-webkit-line-clamp`, for text from left to right.
- `:has()` and `:nth-child(… of …)`. Only what depends on a change is restyled.
- Fixed boxes are painted in the stacking context that they are in, like the backdrop of a dialog.
  Opacity applies to what is outside of a box as well.
- Text next to text fields and checkboxes is level with them.
- `aspect-ratio` of flex and grid containers whose width depends on their parent.
- The legend of a `<fieldset>` is on its border, and `appearance: none` lets pages draw checkboxes and radio buttons.
- XPath: `document.evaluate()` and its relatives.
- Promises run after each timer and each event listener.
- `indexedDB`. The browser keeps the data, and all documents and workers of an origin share it.
- `Intl` with the data of all languages: numbers, currencies, percentages, units, dates, time zones, relative times and
  segmenting. The names of units, regions, languages and currencies are only in English. The data adds 16 MB to the
  browser.
- Sounds and videos aren't played, but their elements have the usual functions, so that pages can tell.
- Streams: `ReadableStream`, `WritableStream`, `TransformStream` and text decoding in parts. The bodies of responses
  arrive in parts, bodies of requests are sent as a whole.
- `WebSocket`, `EventSource`, and `BroadcastChannel` between the tabs and frames of an origin. The WebSocket protocol is
  handled by `tungstenite`, over connections that `reqwest` makes.

To run it: `cargo run -rp browser --no-default-features --features strict-rust,javascript`
- The parts of sliders and `<progress>` can be styled, by the names that Chrome, Safari and Firefox have for them, and
  `-webkit-line-clamp` works in stylesheets.
- Gradients with several hard edges, towards corners, with hints, and in other color spaces like `in oklch`.
- Collapsing table borders: the borders of cells, rows, groups, columns and the table compete as the standard says.
  Tables have captions, and cells fill their rows. Content of a table that isn't in a cell gets an anonymous one, and
  cells without a table get a table. Cells in a row aren't aligned by their baselines yet.
- `position: relative` moves inline elements, such as `<sub>` and `<sup>` with most CSS resets.
- `counter()`, `counters()` and quotation marks in generated text, all numeric and alphabetic list styles, tab stops,
  hyphens at `&shy;`, and `filter`
  in the browser, without `url()`. `@counter-style` works, without images.
- `@container` size queries and the `cq*` units, and size containment. This needs a change in Stylo, which is why there
  is a copy of it in [`vendor`](vendor/README.md).
- `::first-letter`, also as a drop cap, and `::first-line` without its background and decorations.
- `resize`, with a corner to drag on `<textarea>` and scroll containers, and emoji in color.
- Small capitals for fonts that have none, and SVG backgrounds are repeated.
- Images that can't be loaded show their `alt` text, and `overflow` on `<body>` applies to the viewport.
- Background images and `background-clip: text` for inline elements.
- Buttons, text fields and other controls have the fonts, sizes and looks that they have in Chrome.
- On Linux, fonts with the same metrics replace Arial, Times New Roman, Courier New and some others. The browser uses
  the first two for `sans-serif` and `serif`, as Chrome does.

## Pull requests merged from upstream contributors

These changes are the work of the people listed here, who proposed them to the upstream project.
Their commits are merged with the original authorship. Thank you!

| Pull request | Change | Author |
| --- | --- | --- |
| [#1207](https://github.com/DioxusLabs/blitz/pull/1207) | layout: only sync pseudo-elements of inline content when building an inline context | Till0196 |
| [#1298](https://github.com/DioxusLabs/blitz/pull/1298) | Skip nodes dropped before the mutator flushes | Rafael Bachmann |
| [#1343](https://github.com/DioxusLabs/blitz/pull/1343) | Don't re-activate a label from a click on its own control | Dico |
| [#1521](https://github.com/DioxusLabs/blitz/pull/1521) | Clear direct layout children's caches when a node needs relayout | Nico Burns |
| [#1668](https://github.com/DioxusLabs/blitz/pull/1668) | Clear layout_parent on nodes that outlive their layout parent | Luís Duarte |
| [#1794](https://github.com/DioxusLabs/blitz/pull/1794) | Keep active pointer IDs distinct when the counter wraps | Nico Burns |
| [#1797](https://github.com/DioxusLabs/blitz/pull/1797) | Memoise is_or_contains_block during box construction | Bharat Kaurav |
| [#1864](https://github.com/DioxusLabs/blitz/pull/1864) | Cap Tokio runtimes at two workers | Nico Burns |
| [#1547](https://github.com/DioxusLabs/blitz/pull/1547) | Exclude unassociated controls from form submissions | Petra |
| [#1665](https://github.com/DioxusLabs/blitz/pull/1665) | Never serialize empty HTML elements with self-closing syntax | Bahadır |
| [#1724](https://github.com/DioxusLabs/blitz/pull/1724) | Handle zero and negative ordered-list start values | zhangzhaohong-dev |
| [#1942](https://github.com/DioxusLabs/blitz/pull/1942) | svg: resolve currentColor to legacy rgb()/rgba() syntax for usvg | Augusto Amaral, Nico Burns |
| [#1979](https://github.com/DioxusLabs/blitz/pull/1979) | Clear :hover and :active on elements in a removed subtree | Phoenix |
| [#1978](https://github.com/DioxusLabs/blitz/pull/1978) | Recollect inline boxes when the baseline shift changes | Phoenix |
| [#2016](https://github.com/DioxusLabs/blitz/pull/2016) | fix(html): parse innerHTML fragments inside a detached root | GoCoder |
| [#2054](https://github.com/DioxusLabs/blitz/pull/2054) | Give DOM lists item() | Matthew Hall |
| [#2055](https://github.com/DioxusLabs/blitz/pull/2055) | CSSStyleDeclaration priority: getPropertyPriority, and setProperty replaces an !important declaration | Matthew Hall |
| [#2061](https://github.com/DioxusLabs/blitz/pull/2061) | Rebuild tables when border-spacing, border-collapse or table-layout changes | Ali-Karaki |
| [#1404](https://github.com/DioxusLabs/blitz/pull/1404) | Give an empty list item with an outside marker a line box | Nico Burns |
| [#1571](https://github.com/DioxusLabs/blitz/pull/1571) | Map the table bordercolor attribute to the table's border colours | connorburgess |
| [#1669](https://github.com/DioxusLabs/blitz/pull/1669) | Apply the opacity of inline boxes to their text | Rui Figueira |
| [#1722](https://github.com/DioxusLabs/blitz/pull/1722) | Honor text-justify: none in inline layout | zhangzhaohong-dev |
| [#1727](https://github.com/DioxusLabs/blitz/pull/1727) | Establish stacking contexts for will-change hints | zhangzhaohong-dev |
| [#1799](https://github.com/DioxusLabs/blitz/pull/1799) | Scale CSS path clips by effective zoom | zhangzhaohong-dev |
| [#1800](https://github.com/DioxusLabs/blitz/pull/1800) | Generate tracks for a column group without columns | zhangzhaohong-dev |
| [#1440](https://github.com/DioxusLabs/blitz/pull/1440) | Drop OpenSSL from the build prerequisites now blitz-net uses rustls | connorburgess |
| [#1234](https://github.com/DioxusLabs/blitz/pull/1234) | Clear stale layout children when an element becomes inline | Dietmar Maurer |
| [#1725](https://github.com/DioxusLabs/blitz/pull/1725) | Support decimal-leading-zero list markers | zhangzhaohong-dev |
| [#1700](https://github.com/DioxusLabs/blitz/pull/1700) | Size auto-layout table columns as Chromium does | Bahadır |
| [#2006](https://github.com/DioxusLabs/blitz/pull/2006) | Support the indeterminate state on native checkboxes | zhangzhaohong-dev |
| [#1519](https://github.com/DioxusLabs/blitz/pull/1519) | Respect readonly and password in text inputs | Nico Burns |
| [#1567](https://github.com/DioxusLabs/blitz/pull/1567) | Implement :focus-visible modality tracking and FocusOptions | GoCoder |
| [#1997](https://github.com/DioxusLabs/blitz/pull/1997), [#1998](https://github.com/DioxusLabs/blitz/pull/1998) | Open popovers in the top layer and support CSS anchor positioning | Phoenix |
| [#2076](https://github.com/DioxusLabs/blitz/pull/2076) | Implement document.cookie | Rothy |
| [#2077](https://github.com/DioxusLabs/blitz/pull/2077) | Implement matchMedia | Rothy |
| [#2082](https://github.com/DioxusLabs/blitz/pull/2082) | Add document.implementation.createHTMLDocument (it returns a real document by now) | Rothy |
| [#2056](https://github.com/DioxusLabs/blitz/pull/2056) | Run a script inserted by script when it is first connected | Matthew Hall |
| [#1221](https://github.com/DioxusLabs/blitz/pull/1221) | Drop cached images that no node shows any more | Till0196 |
| [#1815](https://github.com/DioxusLabs/blitz/pull/1815) | Draw a text input's placeholder in the style of its ::placeholder | Danila Poyarkov |
| [#1325](https://github.com/DioxusLabs/blitz/pull/1325) | Paint input placeholders (only its tests and default color) | Kevin Goedecke |
| [#1119](https://github.com/DioxusLabs/blitz/pull/1119) | Web Animations (only the playback state machine and script bindings, adapted) | Nico Burns |
| [#1321](https://github.com/DioxusLabs/blitz/pull/1321) | Implement single-select `<select>` element (the drop-down, extended for lists with rows and scripts) | Nico Burns |

## Reviewed but not merged

- #1201, #1491, #1715, #1808 and #2067 each broke web platform tests that pass on main.
- #1513 needs updating for the current text editor API.
- #1564 painted lines outside the range its own test allows at a scale of 2.
