<p align="center">
  <img src="docs/images/hero.png" alt="The GoonCave library on a computer and on a phone">
</p>

# GoonCave

[![Latest release](https://img.shields.io/github/v/release/LiukScot/gooncave)](https://github.com/LiukScot/gooncave/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/LiukScot/gooncave/total)](https://github.com/LiukScot/gooncave/releases)
[![Stars](https://img.shields.io/github/stars/LiukScot/gooncave)](https://github.com/LiukScot/gooncave/stargazers)
[![CI](https://github.com/LiukScot/gooncave/actions/workflows/ci.yml/badge.svg)](https://github.com/LiukScot/gooncave/actions/workflows/ci.yml)
[![Licence: GPL-3.0](https://img.shields.io/github/license/LiukScot/gooncave)](LICENSE)

GoonCave is one library for everything you favorite on e621, FurAffinity,
any booru site, and soon Twitter and Bluesky too. It lives on your own
devices and stays in step with every site.

## What you get

- **Every site, one gallery.** Favorites from e621, e926, Danbooru, Gelbooru,
  Rule34, FurAffinity and Szurubooru sites land in one library. Favorite a
  picture in GoonCave and the site follows; favorite it on the site and
  GoonCave follows.
- **Yours, on your disk.** The files live on your device. There is no server
  and no GoonCave account, and your site logins never leave the device.
- **Search like on a booru.** `a b`, `~a ~b`, `-a`, `score:>5`, with
  suggestions from your own tags. A tag also finds its aliases and everything
  filed under it, whichever site the picture came from.
- **Tags for files that have none.** A WD14 model tags a file with no source,
  and the source finder looks for where it came from through Fluffle and
  SauceNAO.
- **Explore without leaving.** Search your sites from the same screen, follow
  artists and get a feed of their posts, and hide the tags on your blacklist.
  Pools open page by page, and a post shows its parents and children.
- **Computer and phone.** Linux and iPhone, sharing one library through a
  WebDAV folder you choose.
- **Made to be tuned.** Light or dark, with your accent colour. Remap the
  keyboard shortcuts, choose the quick button on each page, and act on many
  pictures at once. There is also a history of what you have seen, an offline
  mode, and an option that swaps a picture for a better copy when a site has
  one.

## Screenshots

<p align="center">
  <img src="docs/images/explore.png" alt="Explore: one grid of posts from three sites, with the panel that picks the sites, the order and the tags">
</p>
<p align="center">
  <img src="docs/images/sources.png" alt="A file with no tags and no source, and the same file after GoonCave found its post: tags by category and the source site">
</p>
<p align="center">
  <img src="docs/images/subscriptions.png" alt="Subscriptions: the artists you follow and a feed of their new posts grouped by day">
</p>

## Download

From the [latest release](https://github.com/LiukScot/gooncave/releases/latest):

- **Linux.** Download `GoonCave-linux-x86_64.flatpak` and open it, or run
  `flatpak install --user GoonCave-linux-x86_64.flatpak`. Updates arrive with
  your other Flatpak apps.
- **iPhone.** Download `GoonCave-iphone.ipa`, then sign and install it with a
  sideloading tool.

## Learn more

- [Development](docs/development.md): building, running and the checks.
- [Features](docs/feature-inventory.md): every screen and setting.
- [Sync](docs/sync.md): sharing the library between your devices.
- [iPhone app](ios/README.md): how it is built and installed.
- [Product](PRODUCT.md): what is built and why.

## Licence

[GPL-3.0-or-later](LICENSE).
