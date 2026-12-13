# Map View

The Map view plots every geotagged photo in your library on an
interactive world map. Pan, zoom, and click clusters to drill into
specific places.

## What you see

- **Clusters** — at zoomed-out levels, nearby photos are grouped into
  circular badges showing the photo count.
- **Pins** — individual photos at high zoom.
- **Filmstrip** — clicking a cluster or pin opens a side panel with
  the photos for that location and a scrollable filmstrip.

## Map tiles

Smriti uses [OpenStreetMap](https://www.openstreetmap.org/) tiles via
[MapLibre GL](https://maplibre.org/). Tiles are downloaded on demand
when you pan to a region for the first time, then cached locally on
in the app's WebView storage. Fresh cached tiles avoid network requests;
expired tiles are refreshed when online.

**Cache location:** the WebView Cache API, shared by Map and the photo-detail
minimap. Use Settings to manage it; it is not stored on the photo drive.

**Cache size cap:** configurable in **Settings → Map → Tile cache
size**. The default 500 MB is enough for the regions you regularly
visit; older inserted tiles are evicted first.

Both Map and photo location minimaps can request tiles while visible.

## Working offline

Once you've panned over a region in Map view, those tiles are
available offline until evicted or cleared. Useful before a trip
where you know you'll want to browse without connectivity.

To clear the cache (e.g. before donating the drive), use
**Settings → Map → Clear tile cache**.

## Journeys

**Map → Journeys** lists the trips found in your photos: times you left
the places you live and went somewhere, by road, rail, air or on foot. They
are found from where and when photos were taken, not from place names, so
a mountain valley or a beach far from any town counts like anywhere else.

- **Home moves with you.** A place is home while your photos keep coming
  back to it over weeks. After a move, the new city becomes home within a
  few weeks; a hostel or work city and the family home can both be home.
  One long holiday never becomes home. A home set in **Settings** is always
  home.
- **Kinds of journey.** A round trip, a move (the old home stops being
  home), travel between two homes, or still open (no photo back home yet).
- **Photos without a location** belong to a journey while they keep
  coming day by day, and are placed between the photos around them,
  marked "place estimated".
- **Someone else's photos at home** (a shared family library) don't cut a
  trip in two: a photo at home while the trip carries on far away is
  ignored.

Open one to relive it: the route on the map beside the photos, day by
day. Scroll the photos and the map follows; **Relive** moves along by
itself, and any touch hands control back. Flights show dashed, and
stretches with no photos between two places show as a straight dotted
line, since the way taken isn't known.

**3D.** Where the land rises, the journey opens in 3D with a height strip
under the map (metres and feet), highest point marked. Elevation comes
from public terrain tiles, downloaded the first time an area is shown and
then cached with the map tiles (see [Privacy](../../PRIVACY.md)). Offline,
or on a computer whose graphics can't keep up, the map stays flat.

An album or memory that is mostly one journey has a **Relive** button too.

## Photos without GPS

Photos that lack EXIF GPS tags don't appear on the map. You can
still find them in:

- The Timeline (everything's there)
- A search for the place name (if the place was filled in manually)

## Place names

When GPS is present, Smriti resolves it to a city + country via the
local **GeoNames** database (part of the asset pack). Place names
feed into [Search](search.md) and album-suggestion detection. If
your photos have GPS but no place names yet, run **Settings → Fill
in place names**.

The GeoNames data ships with the asset pack — it's offline.
No request to a geocoding API.

## See also

- [Search](search.md) — find photos by city or country
- [Albums](albums.md) — trip suggestions use geographic clusters
- [Privacy](../../PRIVACY.md) — map tile requests are the one
  always-on network call
