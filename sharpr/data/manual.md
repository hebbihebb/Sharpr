# Sharpr Manual

Sharpr is a local-first image curation viewer for GNOME. Visual search runs a model on your own computer, from files you install yourself; its managed runtime uses loopback only.

## Library And Filmstrip

Main Menu → Library → **Open Library Root…** chooses the one library folder, retaining its buckets and known files. Its image-containing subfolders appear in the sidebar. Disabled folders stay excluded, including from Info’s identical-copy count and background bucket re-linking. Narrowing the root hides outside members; widening restores them. Choose a sidebar folder to load its images. Thumbnails decode in the background, with visible images prioritized over preload work. Click an image to view it; Ctrl-click adds or removes images from the selection, Shift-click selects everything from the last clicked image to this one, and Ctrl+A selects all. A selection made this way counts even when it is down to one image: actions such as export, Delete, and Add to Bucket use it rather than the image you are viewing.

## Viewer Shortcuts

| Shortcut | Action |
| --- | --- |
| Alt + ← / → | Previous / next image |
| Scroll | Zoom in / out at the pointer |
| Ctrl + 0 | Fit image to the viewer |
| Ctrl + F | Search: describe the images you want; filter words such as 4k, png, 16:9 or upscaled become chips |
| Ctrl + B | Add the selected images to a bucket |
| Ctrl + Shift + B | Add to the last successful bucket again |
| Ctrl + Shift + C | Compare the selected images |
| Ctrl + A | Select all images shown |
| Ctrl + E | Export the selection |
| Ctrl + I | Image info: file, folder, camera, resolution score, buckets |
| Shift + F10 | Image menu: copies, compare, file actions |
| F9 | Toggle Library sidebar |
| Double-click or F11 | Toggle fullscreen presentation; Escape exits after closing Info |
| Delete | Move selected images to trash |

The corner readout appears on pointer movement. Hover expands that same card into Info; leaving collapses it. Click or Ctrl+I pins it; Escape closes it. Right-click the large image for the same menu as the filmstrip. The keyboard image menu also works in fullscreen.

## Visual Search

Start typing anywhere, or press Ctrl+F, and describe what you are looking for: `mountains at dusk`, `woman on a sofa`, `watercolor`. Images whose file names contain the words come first, then the closest images by content, 200 at a time; **Show More** adds the next 200. Search covers the current folder or bucket unless **Whole library** is on. Updating a bucket keeps your current search and filters; clearing the search shows its updated members. Filter words such as `4k`, `png` or `16:9` become chips and narrow the results first.

Put `-` in front of a word to leave things out: `tower -water` finds towers without the images that look most like water (and files named after it), `-png` leaves out PNGs, and `-16:9` leaves out 16:9 images. Each becomes a "Not …" chip when you type a space after it or press Enter; click it to edit it as text again. A minus word leaves out the tenth of the library that looks most like it. If some still show through (a tower with a little water in it, say), use two minus signs: `tower --water` leaves out the 30% most like water, a "Strictly not water" chip, at the cost of hiding some good results too.

**Show Similar** on the image menu finds the pictures that look like that one. It runs as a search over the folder or bucket you're in, or the whole library when **Whole library** is ticked: a "similar to …" chip shows the image, which comes first. **Exact** lists versions of the picture: copies, and resized, converted, cropped or edited ones. **Close** adds the nearest pictures, at least a dozen, and whole series that stand out, such as bursts and AI variants. **Similar** (the default) lists every other picture closest first, 200 at a time with **Show More**. Other versions of the image in its own folder show only under Exact. Select some and Compare them to keep the best; nothing is moved or trashed unless you choose it. Filter chips still narrow the list, and removing the chip or pressing Escape goes back. An image that isn't indexed yet shows alone. Info says how many pictures across the library stand out as close to the image, such as "6 close images" (its versions elsewhere and whole series, not the nearest dozen every picture has); click it to open Show Similar at Close with Whole library ticked.

The line under the search box says how well the results match and how much of the library is indexed. "Only weak matches" means the words may not fit anything there. Main Menu → Library → Library Overview… shows indexing progress and can rebuild the index from scratch.

Visual search needs the EmbeddingGemma 2 model, installed once into the model folder available from Library Overview. Indexing then runs in the background at the lowest priority, on the graphics card when a GPU build is installed (Preferences → Library → Use Graphics Card): about 20 minutes for a library of 6,000 images, against several hours on the processor. It resumes after a restart. Until the model is installed, or before any images are indexed, search matches file names only.

## Buckets

When opening an older library, **Preparing library…** may appear while Sharpr backs up and upgrades its buckets in the background. If this fails, a message explains why: folder browsing stays available, and bucket controls remain disabled until the upgrade succeeds. Your originals and legacy tags stay intact.

To keep search results, click **Add to Bucket…** under the search box. With images selected it adds those; otherwise it offers the strong matches or everything shown, then asks for the bucket, where **New Bucket…** makes a new one. A quick way to pick: Shift-click the last good result to select everything above it, then Ctrl-click any you don't want. Several searches can fill the same bucket.

Buckets are hand-picked groups of images; the files stay in their folders. A bucket remembers each image by its content, so it keeps it after the file is moved or renamed outside Sharpr. Add the selected images with Ctrl+B or by dragging them onto a bucket in the sidebar.

**Edits.** Crop Copy, Export and Duplicate put the original and the new copy in a bucket under **Edits**: **Cropped**, **Exported** or **Duplicated**, made the first time they are needed. To compare a copy with its original, open that bucket, select the two, and press Ctrl+Shift+C; it works for copies saved inside your library, outside the Work folder. Remove images, or the whole bucket, when you are done; the files stay. Preferences → Library → **Collect Edits in Buckets** turns this off.

Tags are retired. Main Menu → Help → Library Maintenance → Turn Tags into Buckets… offers each old tag as a new bucket. Your tags themselves are kept, unused, and Main Menu → Help → Library Maintenance → Remove Old Automatic Tags… clears the format and resolution tags Sharpr once added (a backup is made first).

## Copies And Resolution

Main Menu → Library → **Find Copies…** looks among the images in view (the open folder, bucket, or search results) and finds exact copies (the same file in several places) and resized or converted copies of the same picture, such as a 1080p JPEG of a 4K PNG, or a WebP conversion. Crops, mirrored versions, and merely similar pictures should not count: every copy must have the same shape as the one kept and look the same as it in a small colour version. Look over each group before moving anything. Each group lists resolution, format, size, and folder with the highest resolution first, marked **Keep**. Nothing is ticked: tick what should go, or use **Select All Extras** (everything but each Keep) and **Select None**. A group's **Compare** button opens it in Compare, the copy marked Keep on the left; dismiss the ones you don't want, and **Done** brings you back with those ticked and the rest not. **Move to Trash…** asks before anything moves, warns when a whole group is ticked, and reports files it couldn't move. A file that changed after the search stays where it is, and so does the rest of a group whose kept copy changed or disappeared. Finding resized and converted copies needs the visual-search index; without it, only exact copies are found. On a large library, comparing similar pictures can take a little while; the window counts them as it goes, and closing it stops the search.

To find low-resolution images, type `below 4k` (or `<1080p`) in search; `4k` finds images of at least 3840×2160 in either orientation.

**Real detail.** Pixels aren't the whole story: an image upscaled earlier can have 4K pixels but only 1080p of detail. In the background Sharpr estimates how much detail each image really holds, shown as a resolution in Info ("Real detail ≈ 1920×1080 · looks upscaled", or "Real detail: full 3840×2160"). It scales each image down to a ladder of sizes and back up, and finds the smallest size that loses almost nothing, measuring only textured areas, because sky, gradients and minimal art hold no detail at any size. An image with too little texture says "can't tell" instead of being called low, and images under about 1120 pixels on the short side are too small to measure; the below-4K filter covers those. The same image always gives the same answer. Type `upscaled` (or choose Sort and Filter → Looks Upscaled) for images whose detail is clearly below their pixel size; `4k upscaled` finds fake 4K. Sort and Filter → Real Detail puts the lowest detail first. Images not measured yet never match the filter and sort last, and the status line says how many there are; Library Overview shows how far measuring has got. What it can't see: AI upscalers that invent new fine detail, such as SeedVR2, can come out as full detail.

## Replace Originals With Upgrades

After upscaling or editing images in another tool, select the new images and choose **Replace Originals With These…** on the image menu; the same item is on a folder's and a bucket's right-click menu, for all their images. Sharpr finds each new image's original through the visual-search index: only a strong match (a resized, converted or lightly cropped version of the same picture) is proposed. When several images could be the original, such as the Wallpapers file and a cropped copy, you choose. Images with no strong match are listed with the reason, and **Pick original…** reviews one beside its closest images, each labelled **weak match**; nothing is ever paired for you. Images not yet indexed for visual search say so.

The review is Compare in replace mode: the original on the left, the new image on the right. **Replace** (R) chooses it, **Skip** (S) leaves both, **Keep Both** (B) keeps both where they are, and Ctrl+Z goes back one image. With several possible originals, put the one to replace beside the new image with the thumbnail strip; **Also trash the other matched copies** (off unless you tick it) trashes the rest too. Escape or **Done** ends the review early; images not reached are skipped.

Nothing changes until you confirm the list at the end. Then each new image moves into its original's folder under the original's name with its own extension (`sunset.jpg` becomes `sunset.png`; a name already taken gets a suffix), takes over the original's buckets, and the original goes to the system trash. **Undo** puts the files, their places and their buckets back. A pair on another drive is skipped: move the new image next to the original first. The new file keeps its own modified date. If Wallslæd is running, its favourites and "never show" choices follow the file.

## Compare

Select two or more images (Ctrl-click, Shift-click, or Ctrl+A), then right-click one and choose **Compare Selected Images**. Compare shows them two at a time, in filmstrip order, and never changes files.

- **Side by Side**, **Split**, and **Flip** change how the pair is shown. In Split, drag the divider. In Flip, **Space** switches between the two, and only the shown image's caption appears. Space also switches to Flip from the other modes.
- Each image's **caption** sits in its outer corner: the filename, then resolution, format and file size. The resolution of the image with more pixels is marked in the accent colour.
- **Zoom:** scroll to zoom at the pointer, drag to pan, double-click for 100% or back to fit. **Fit** and **100%** do the same from the toolbar.
- **Linked zoom** (on by default) keeps both images on the same region, even when they have different resolutions, as for a 4K original and its 1080p copy. Turn it off to zoom and pan each side separately in Side by Side.
- **Choose** from the thumbnail row centred below the pair, which shows while three or more images remain. Hover a thumbnail and click its **L** or **R** half to show it on that side. From the keyboard, Tab into the row, move with the arrow keys, and press **L** or **R**; **Enter** shows it on the right. L/R badges identify the pair, and choosing the opposite image swaps sides without dismissing either. The count beside the row says how many images remain.
- **Keep Left** (**←**) or **Keep Right** (**→**), on the centre line under the images, keeps that side and dismisses the other image; the next candidate takes the other's place. These choices never trash files. **Undo** or **Ctrl+Z** brings back the last image dismissed. When one image is left, a line says so in place of the Keep buttons.
- **Done** (or **Escape**) returns to browsing with the images you didn't dismiss selected.

The side panels make way while Compare is open. Delete, Rename (F2), Duplicate (Ctrl+D), and the image menu (Shift+F10) are off, as they are while cropping. An image that can't be read shows its error in its own half of the canvas and can't be kept; the other image still can. Search and filter chips make way for the mode controls in the top bar; returning restores them.

## Export

Select images and press Ctrl+E, or right-click → **Export…** in the filmstrip or viewer. **Format** starts at **PNG**, with **WebP** and **Original** as alternatives. Each operation remembers your explicit format choice independently; upgrading preserves the previous destination and WebP options but starts with PNG. **Original** uses each image's own format, including mixed-format selections. WebP offers lossless encoding (the default) or a lossy quality; those controls only appear for WebP. Choose the folder (**Wallpapers** is one click), and optionally **Fit Within** a size such as 3840×2160, which only shrinks larger images. Folder selection keeps the edited options. Click **Export** or activate its button from the keyboard to start; **Cancel**, Escape, the close button or a click outside cancels. The background notification counts progress and can cancel, keeping finished images and leaving no partial file. Each copy has a unique name and the correct extension (`name.png`, `name-1.png`, …); originals never change. Unsupported Original encoders are reported per image, without falling back to another format.

**Precision and color.** PNG keeps decoded 8/16-bit samples and transparency. For standard raster sources it retains compatible embedded ICC profiles, and PNG sources retain their gamma, chromaticities and other color-definition chunks. Pixels are saved upright; stale EXIF orientation and unrelated metadata are not copied. A profile incompatible with the decoded pixels is rejected with a conversion message. JPEG XL, AVIF and HEIC color-profile metadata is not copied; check their colors in your editor. AVIF/HEIC currently decode at 8-bit. PNG cannot preserve floating-point/HDR sample values and reports an error rather than silently quantizing them; choose Original where supported or prepare SDR in an external editor. WebP uses 8-bit color even when lossless, so higher-depth inputs are converted, and color profiles are not copied. Original JPEG, AVIF and HEIC outputs are re-encoded at maximum quality (AVIF/HEIC as 8-bit); another lossy encode is possible. Original PNG/TIFF retain supported depth and alpha, and Original WebP/JPEG XL use lossless encoding.

**16:9 Guide** (Ctrl+G, or the right-click menu) outlines the largest 16:9 area over the image and dims the rest: an image wider than a wallpaper overhangs at the sides, a taller one above and below. Drag a corner square to resize it, or its outline to move it; dragging inside still pans a zoomed image. The guide stays where it is while you zoom and move between images; hide and show it again to fit it to the image. While it is shown, Crop Copy of the viewed image (or Ctrl+Shift+G) starts with the selection on the guide. The guide changes no files.

**Crop Copy…** on the filmstrip or viewer image menu crops in the viewer at full size: side panels make way (F11 for fullscreen), and you drag the selection or its corners in 16:9 or freely. The top bar shows the aspect, live pixel dimensions, **PNG / WebP / Original**, destination, **Cancel** and **Save Copy**. PNG is the initial default, including when the source is JPEG. **Save Copy** or Enter saves the selected full-resolution pixels without resizing, in the selected format and export folder (Wallpapers unless you chose another); Escape cancels. WebP crops always use lossless encoding. The precision/color limitations above apply to both crop and export. Animated GIF inputs use the first frame. If the image changes on disk while cropping, Save Copy refuses to crop the changed file.

**Workbenches.** Select one or more images and press Ctrl+Shift+W or choose File Actions → Send to Work. Pick a Workbench to move the originals into its `originals/` subfolder. The Work sidebar browses all images in each Workbench, including nested folders. Use its header controls to add a subfolder or compare images. Undo on the move notice returns the originals to their folders.

**Rename and Move.** File Actions → Rename (F2) opens with the name selected, ready to type over; the extension stays as a chip beside it (click the chip to change it too), and Enter renames. Rename and Move to Folder carry bucket membership and retained legacy tags to the new path. A missing image’s bucket or tag records still reserve its name: choose another name when renaming, or let Move choose the next free one.

**Copy to Clipboard.** The image-menu command prepares the full image in the background, in its displayed orientation. You can keep browsing; repeated copy requests keep the latest image. A failure is reported without replacing the clipboard contents.

**File copies.** Duplicate (Ctrl+D) and File Actions → Copy to Folder create new files with unique names, choosing `name (copy)` and numbered copies when needed. Existing files and links are never replaced.

## Preferences

Preferences holds the library root and graphics-card indexing setting. Library Overview holds counts, progress, and the model folder. Help has the guide, shortcuts, About, and the legacy tag maintenance tools.
