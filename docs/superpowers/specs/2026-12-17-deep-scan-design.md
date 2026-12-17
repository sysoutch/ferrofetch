# Deep scan: design

Date: 2026-12-17. Status: approved by the user on 2026-12-17 ("Yes, build it").

## Intent

"Scan page for links" reads one page. The user wants to give a parent page and have
Ferrofetch follow the links on it, scan those pages too, and collect the files it finds
into the Link Grabber.

## What it does

- A page link in the Link Grabber gets a second action, "Scan deeper…", beside "Scan
  page for links". It opens a small dialog: depth, and whether to leave the site.
- **Depth** is how many levels of pages below the given page are followed: 1 (default)
  to 3. Depth 1 scans the given page and every page it links to.
- **Same site by default.** Only pages on the given page's host (subdomains of the
  same registrable name count as the same site only if the host is equal; keep it
  simple: equal host) are followed. A switch "Also follow links to other sites" lifts
  that for pages; file links are always collected wherever they point.
- **Limits.** At most 200 pages per scan, the existing per-page time limit and size cap
  of the page scan, and the Link Grabber's "checks at once" and "per host" limits. A
  page is fetched at most once per scan. The scan can be cancelled; what was found so
  far stays.
- **What is collected.** The links the existing page scan already treats as file links
  (archives, documents, images, audio and video files, disk images and the like),
  de-duplicated, added to the page's package like the results of an ordinary scan,
  then checked as usual. Each keeps the page it was found on as its source.
- **Progress.** While it runs the page link shows pages scanned, pages waiting and
  files found; at the end one notice says how many pages were read, how many files
  were found, and whether a limit stopped it.

## Non-goals

- No site-specific code, no running of page scripts, no sign-in, no reading of embedded
  players or media streams. Only links present in the page's HTML are followed.
- No scheduled or repeated scans.

## Constraints

- The engine's rules hold: no network or blocking work on the actor; plugins and the
  proxy rule are used as for every other request (a proxy that cannot be used fails the
  scan; never a direct connection); logins typed inside links never reach a text.
- Fetches go through the same client, headers and limits as the existing page scan.
- English and German for every new text. Windows, Linux and macOS must compile.

## Approaches

1. **Extend the existing page scan with a bounded breadth-first walk in the engine
   (chosen).** One code path for fetching and link extraction, limits enforced in one
   place, cancellable like other grabber work.
2. A separate crawler component: more code for the same result.
3. Doing it in the page: impossible, the page may not fetch remote content.

## Left to the builder

The walk's data structure, how progress is reported on the link, and where the dialog
lives, following the patterns of the existing scan and dialogs.
