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

Open one and it shows the whole route over satellite imagery, in 3D
where the land rises. **Relive** flies along it: the camera pulls back for
long stretches and comes down at the moments worth stopping for, about a
few dozen of the best photos (favourites, sharp shots, the people you
know; never screenshots or near-black frames), each shown where it was
taken. The strip along the bottom is the journey in time, with the height
of the land along it and each day marked, named for where it went (the
first day from home, the last back to it); drag it to go anywhere, or use
← and → to step between moments and Space to pause. Dragging the map pauses
too, so you can look around. **Photos** lists every photo, day by day, and
at the end you can save the journey as an album.

The line is drawn from the photos: where they are close together they are
the way you went (a trail walked, a town wandered), with a phone's wander
and wrong leaps taken out. Between two photos far apart the way isn't
known, so the line goes straight, dotted. **Roads** fills those gaps with the road
between: Smriti asks the OpenStreetMap route service for each gap, its
ends rounded to about a kilometre, once per journey, and keeps the answer.
A road far longer than the gap (a trek with no road) isn't used. It's off
until you turn it on (see [Privacy](../../PRIVACY.md)).

A flight is one dashed line through the air: it rises from where it took
off and comes down where it landed, over a faint straight line on the
ground (how high it is drawn is for show, not the height flown).
Smriti takes a stretch to be flown when it was too far, too fast for the
ground; when photos were taken from the plane on the way; when a journey's
first photo is far from home with none on the way; or when a long way with
no photos leads to a place only passed through before another flight (a
connection). Photos taken on a flight are shown under its line, in
passing; they aren't places the journey stopped at and their heights don't
count. Flights are never sent to the route service.

**Place names.** The place names installed with Smriti cover towns of
1,000 people or more. For a journey's stops, Smriti also downloads, once,
the full GeoNames list for each country you have at least a few photos in
(`download.geonames.org`; India is a 16 MB download and about 55 MB on disk;
the request names only the country). With it, stops are named after the village, mountain pass,
lake, peak, glacier, waterfall or temple they were at ("Khardung La",
"Gangotri") rather than "55 km from" the nearest town. A journey's title
still names the towns everyone knows ("to Leh"). Near a city, or
within 10 km of a town, the town's name is still used. Countries are fetched in the background, one
at a time; offline, it waits and tries again later.

**Imagery and 3D.** Satellite imagery (Esri World Imagery) and elevation
(public terrain tiles) are downloaded the first time an area is shown and
then cached with the map tiles (see [Privacy](../../PRIVACY.md)). **Map**
switches to OpenStreetMap; **3D** turns elevation on or off. Offline, it
falls back to the plain map; on a computer whose graphics can't keep up,
it goes flat.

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
