# Sharpr Manual

Sharpr is a fast, offline image curation instrument for Linux: find, judge, sort and prepare wallpaper-grade images. Visual search runs a model on your own computer, from files you install yourself; its managed runtime uses loopback only. The one thing that can reach another computer is the ComfyUI bridge, which is off until you turn it on and talks only to a server on your own network. Originals are never modified, and nothing is deleted except by moving it to the system trash when you ask.

Every key is listed in the Keys Sheet: press **Ctrl+?** (or Main Menu → Help → Keyboard Shortcuts). It opens on the keys of the mode you are in, and typing filters it.

## Library And Filmstrip

A library is one or more root folders. Main Menu → Library → **Open Library Root…** chooses the first root, keeping your buckets and known files; **Add Library Root…** adds another (Preferences → Library Roots does the same). Each root is a top-level entry in the sidebar, its folder icons in the root's own colour. Right-click a root → **Remove from Library** takes it out while another root remains; its files and buckets stay untouched on disk.

Choose a sidebar folder to load its images, including those in its subfolders. Right-click a folder → **Disable Folder** to leave it out of every scan, search, index and file action; **Enable Folder** brings it back. Thumbnails decode in the background, with visible images first.

**F9** shows or hides the Library. When space is tight it opens over the image. Drag the divider or Tab to it and use the arrow keys. Shift makes larger steps, Home and End go to the limits, and Enter or a double-click restores the default width.

The **breadcrumb** above the viewer says where you are, from the library root or the top bucket down. Click a step to go there; when the window is narrow, the steps that do not fit are in the **…** menu. Click the last step, or press **Ctrl+L**, to go anywhere by name: type part of a folder, bucket or Workbench name, choose with ↑ and ↓, and press Enter. Each result shows the path it sits in, so two folders of the same name can be told apart. Before you type, the list starts with the places you were in last.

**Back** and **Forward**, beside the breadcrumb, go through the places you opened. The mouse's back and forward buttons do the same. A place comes back as you left it: the image you were viewing, the selection, the scroll position, the sort order, and the search if one was running. Sharpr forgets them when it closes.

Click an image to view it. Ctrl-click toggles images in the selection without moving the viewer, Shift-click selects a range from the anchor (Ctrl+Shift-click adds a range), dragging in the filmstrip gutter or empty area below the rows draws a selection band, and Ctrl+A selects all loaded images. From the keyboard, arrows navigate, Shift+arrows extend or shrink the range, Ctrl+arrows move focus without changing the selection, and Ctrl+Space toggles the focused image. A selection made this way counts even when it is down to one image (export, Delete and Add to Bucket use it rather than the previewed image), and unmarking the last image leaves an explicit empty selection so file actions stay disabled until you navigate or press Esc. While an explicit selection is active, the **selection strip** at the filmstrip's foot shows the count, **Compare Ctrl+⇧C** (when 2 or more are selected), and **Esc** (clears the selection); **Table Alt+T** stays once in the filmstrip header bar.

The corner readout appears on pointer movement: resolution and format, the below-4K hint, and bucket membership. Hover expands that same card into Info; leaving collapses it. Click or Ctrl+I pins it; Escape closes it. Right-click the large image for the same menu as the filmstrip; Shift+F10 or Menu opens it from the keyboard, also in fullscreen.

| Key | Action |
| --- | --- |
| Alt+← / Alt+→ | Previous / next image |
| Ctrl+L | Go to a folder, bucket or Workbench by name |
| Alt+Shift+← / Alt+Shift+→ | Back to the last place / forward again |
| Scroll | Zoom in / out at the pointer |
| Ctrl+0 | Fit the image to the viewer |
| Ctrl+F, or start typing | Search: describe images, or type filters such as 4k, png, 16:9 or upscaled |
| Ctrl+B / Ctrl+Shift+B | Add to a bucket / to the last bucket again |
| Ctrl+Shift+C | Compare the selection |
| Alt+T | Put the folder, bucket, Workbench, search or selection on the Table |
| Ctrl+A | Select all images shown |
| Shift+↑ / Shift+↓ | Extend or shrink the selection (Ctrl+Shift adds) |
| Ctrl+↑ / Ctrl+↓ | Move focus without changing the selection |
| Ctrl+Space | Toggle the focused image in the selection |
| Ctrl+E | Export the selection |
| Ctrl+I | Image info |
| Ctrl+Z | Undo the action on the receipt line, while it shows |
| F9 | Show or hide the Library sidebar |
| Double-click or F11 | Fullscreen presentation |
| Escape | Close Info, then search, then the selection, then fullscreen |
| Delete | Move the selection to the trash |

**The receipt line.** What an action did appears in one line at the foot of the viewer, for example `Sent 3 files to Work/Vestrahorn   Open Ctrl+⇧O   Undo Ctrl+Z   ·12s`. Its buttons act on that action; while it shows, **Ctrl+Z** in Browse runs its Undo and **Ctrl+Shift+O** its Open. The countdown says how long Undo stays. When it is gone, it is gone: Ctrl+Z never reaches back to an older action. Long jobs, such as an export or moving many files, show their progress there with **Cancel**. **×** dismisses it.

## Visual Search

Start typing anywhere, or press Ctrl+F, and describe what you are looking for: `mountains at dusk`, `woman on a sofa`, `watercolor`. Search covers the current folder or bucket unless **Whole library** is on. Images whose file names contain the words and every strong visual match come first, together, in the sort order you chose. **Show More** adds weaker matches below them, closest first, 200 at a time. With no strong match, the closest 200 show at once, closest first. The line under the search box says how well the results match and how much of the library is indexed ("4,210 of 5,812 images indexed"); "Only weak matches" means the words may not fit anything there. Weak matches are never shown as if they were good ones.

Filter words such as `4k`, `png` or `16:9` become chips and narrow the results first. Put `-` in front of a word to leave things out: `tower -water` finds towers without the images that look most like water (and files named after it), `-png` leaves out PNGs, and `-16:9` leaves out 16:9 images. Each becomes a "Not …" chip when you type a space after it or press Enter; click it to edit it as text again. A minus word leaves out the tenth of the library that looks most like it; two minus signs (`tower --water`) leave out the 30% most like it, at the cost of hiding some good results too.

Whole-library results say how they relate to Work: a small label over the thumbnail reads `In Work/<name>` for a file in a Workbench, `Work: <name>` for an image sent home from one, `Copy in Work/<name>`, or `Near-duplicate here` (in the warning colour) for a leftover original beside its edit. Files under a `rejected/` folder of a Workbench come after every other result. Type `-work` to leave Workbench files out; it becomes a "Not in Work" chip.

**Show Similar** (Ctrl+Shift+S, or the image menu) finds the pictures that look like that one, over the folder or bucket you're in or the whole library when **Whole library** is ticked. A "similar to …" chip shows the image, which comes first. **Exact** lists versions of the picture: copies, and resized, converted, cropped or edited ones. **Close** adds the nearest pictures, at least a dozen, and whole series that stand out, such as bursts and AI variants. **Similar** (the default) lists every other picture closest first, 200 at a time. Info says how many pictures across the library stand out as close to the image, such as "6 close images"; click it for Show Similar at Close over the whole library.

With several images selected, the image menu offers **Show Similar to N Images**: pictures close to the group as a whole. Right-click a bucket → **Find More Like This Bucket…** does the same with its images, over the whole library, leaving out the ones already in it.

**Sorting by look.** Three entries in the Sort and Filter menu order the images you are viewing by what they show. **Distinct First** puts the most different pictures first, so near-repeats and series fall to the end. **Least Alike** starts with the images that fit the others least, to find what doesn't belong in a bucket. **Brightness** orders them by how light or dark they are. The first two need the visual-search index.

Visual search needs the EmbeddingGemma 2 model, installed once into the model folder shown in Main Menu → Library → Library Overview…, which also shows indexing progress and can rebuild the index. Indexing runs in the background at the lowest priority, on the graphics card when a GPU build is installed (Preferences → Use Graphics Card): about 20 minutes for 6,000 images, against several hours on the processor. Until the model is installed, or before any images are indexed, search matches file names only and says so.

## Buckets

Buckets are hand-picked groups of images; the files stay in their folders. A bucket remembers each image by its content, so it keeps it after the file is moved or renamed outside Sharpr. Add the selection with Ctrl+B or by dragging it onto a bucket in the sidebar; Ctrl+Shift+B adds to the last bucket again. To keep search results, click **Add to Bucket…** under the search box: with images selected it adds those, otherwise it offers the strong matches or everything shown. Right-click a bucket to rename it, change its colour, move it into another bucket, open it on the Table, or delete it (its images stay).

**Edits.** Crop Copy, Export and Duplicate put the original and the new copy in a bucket under **Edits**: **Cropped**, **Exported** or **Duplicated**. Copies made inside Work stay out of them. Preferences → **Collect Edits in Buckets** turns this off.

When opening an older library, **Preparing library…** may appear while Sharpr backs up and upgrades its buckets in the background. If that fails, the receipt line explains why: browsing stays available and bucket controls stay off until the upgrade succeeds. Tags are retired: Main Menu → Help → Library Maintenance → **Turn Tags into Buckets…** offers each old tag as a bucket, and **Remove Old Automatic Tags…** clears the format and resolution tags Sharpr once added (a backup is made first).

## Workbenches

A Workbench is any folder in your `Work` folder (by default `Pictures/Work`, inside a library root): one image's work or many, with whatever subfolders you like (`upscaled/`, `chatgpt/`, `rejected/`), made in Sharpr or in the file manager. The **Work** section of the sidebar lists them with their image counts; a row shows every image in the Workbench, subfolders included, and its **▦** button opens it on the Table. Right-click a Workbench for **Open on Table**, **Add Subfolder…**, **Compare Workbench** and **Show in File Manager**.

**Send to Work** (Ctrl+Shift+W, or **Send to Work…** on the image menu outside Work) moves the selected originals into a Workbench's `originals/` subfolder and remembers where each came from. Choose a new Workbench, an existing one, or one per image. It is a move, not a copy, so no stray original stays behind. The receipt line names the Workbench, with **Open Ctrl+⇧O** when everything went to one Workbench and **Undo Ctrl+Z**, which puts the originals and their buckets back unless something has changed since.

**Send Home** (Ctrl+Shift+P, or **Send Home…** on the image menu of one image inside a Workbench) moves the result you are happiest with back to the original's folder. Its name starts as `<original name>-<subfolder>` (`Vestrahorn-upscaled.png`) and can be edited. **Use the original's name (original kept in originals/)** gives it the original's name instead, with its own extension: the original moves into the Workbench's `originals/` first, so nothing is lost. If an earlier winner from the same Workbench is already in that folder, it goes back into the Workbench unless you tick **Keep both**; the sheet says which. Buckets follow the winner, Wallslæd is told about the new path (**Relink**), and **Undo** on the receipt reverses all of it.

A sent-home image remembers its Workbench: the readout shows `Work: Vestrahorn (11) ↗`; click it or press **Ctrl+Shift+O** to open that Workbench. If you move an edit out of Work with a file manager and leave its original beside it, a notice under the bar offers **Move original to Work & link** or **Keep both**. An open Workbench follows the disk: new files in any subfolder appear, edits saved in place refresh, and deleted files leave.

## Table Mode

The Table is a zoomable, pannable dark canvas for sorting images into piles. Press **Alt+T**, click **▦ Table** on the filmstrip's bar, use Main Menu → View → Table, or choose **Open on Table** on a folder, bucket or Workbench. With two or more images selected it takes those; otherwise the folder, bucket, Workbench or search results you are looking at. The sidebar and filmstrip step aside; **Done** (Escape or Alt+T) brings everything back as it was.

The bar names the board and says whether its layout is kept: a whole Workbench opened unfiltered shows `saved` (or `saving…`, `loading…`, `save failed`); anything else is a `session` board, kept until another board opens or Sharpr quits. Only whole Workbenches save their layout.

- **Move around:** scroll to zoom at the pointer; Ctrl+drag pans from anywhere, as do dragging empty space and the middle button. **Fit 0** shows everything, **F** zooms to the selection or pile, **Map M** shows a minimap.
- **Select:** click a card, Ctrl-click to add, Shift+drag to lasso, Ctrl+A for all. Arrow keys move between cards and pile heads; Shift+arrows extend the selection.
- **Piles:** drag a card onto another card or a pile, or press **Make Pile G**. A pile's header has its name and a **⋯** menu; **Pile ▾** on the bar offers the same for the focused pile: **Zoom to Pile F**, **Fold / Unfold C**, **Rename Pile… F2**, **Compare Pile**, **Save Pile as Bucket… Ctrl+B** and **Explode Pile ⇧G**. Piles belong to the board; only Save Pile as Bucket makes a bucket.
- **Arrange ▾:** **Auto-Group Loose Cards A** groups cards not in a pile by similarity and leaves your piles alone; **Tidy T** lines things up; **Explode All Piles** dissolves them. A new Workbench starts grouped by similarity, sometimes with a suggested pile name (`~ Mountain dawn`), never written to your images.
- **Arrived:** files that appear while the board is open, or that a saved layout doesn't know, wait in the **Arrived** tray at the top right. **Place All** puts them at the view's centre; **Place as Pile** puts them there as one pile; click a row to peek at it.
- **Undo:** Ctrl+Z and Ctrl+Shift+Z undo and redo layout changes only, and say what they undid. A file action (trash, rename, crop, Send Home) has its own **Undo Ctrl+Z** on the receipt line, which you click while on the Table.
- **Cards:** right-click a card for **Peek Space**, **Compare**, **Show Similar**, **Crop Copy…**, **Add to Bucket… Ctrl+B**, **Send Home…** (one card in a Workbench), **Rename… F2** and **Move to Trash Delete**. **Delete** only ever trashes cards; on a pile it does nothing (⇧G explodes a pile). **Ctrl+B** on cards adds them to a bucket, even inside a pile; on a focused pile head it saves the pile as a bucket. Right-click empty canvas for Fit, Tidy, Auto-Group, Explode All, Place Arrived and Map.

Compare from the Table (Ctrl+Shift+C on two to fifty cards, or a pile's Compare) comes back to the same board with the survivors selected.

## Peek

**Space** on a focused card shows it at full resolution over the board. The bar along its foot reads, for example, `tower.png · 3840×2160   Fit 100 200 400   ‹ ›   Esc`: the zoom buttons (or keys **0**, **1**, **2**, **4**) set the scale, **‹ ›** (or ← →) step to the previous or next card, and **Esc** or Space closes it. Tab reaches every control on the bar. The Arrived tray hides while you peek.

## Compare

Select two to fifty images, then press Ctrl+Shift+C, click **Compare** on the selection strip, or choose **Compare N** on the image menu. Compare shows them two at a time, in filmstrip order, and never changes files.

- **Side by Side**, **Split**, and **Flip** change how the pair is shown. In Split, drag the divider. In Flip, **Space** switches between the two, and only the shown image's caption appears. Space also switches to Flip from the other modes.
- Each image's **caption** sits in its outer corner: the filename, then resolution, format and file size. The resolution of the image with more pixels is marked in the accent colour.
- **Zoom:** scroll to zoom at the pointer, drag to pan, double-click for 100% or back to fit. **Linked zoom** (on by default) keeps both images on the same region, even at different resolutions.
- **Choose** from the thumbnail row under the pair, shown while three or more images remain: click a thumbnail's **L** or **R** half, or Tab into the row, move with the arrows and press **L** or **R** (**Enter** shows it on the right).
- **← Keep Left** or **Keep Right →** keeps that side and dismisses the other image; the next candidate takes its place. These choices never trash files. **Undo Ctrl+Z** brings back the last image dismissed. When one image is left, a line says so.
- **Done Esc** returns to where you came from (browsing, the Table or Find Copies) with the images you didn't dismiss selected.

The side panels make way while Compare is open, and file actions are off. An image that can't be read shows its error in its own half and can't be kept.

## Copies And Resolution

Main Menu → Library → **Find Copies…** looks among the images in view (the open folder, bucket, or search results) and finds exact copies and resized or converted copies of the same picture, such as a 1080p JPEG of a 4K PNG. Crops, mirrored versions and merely similar pictures don't count. Each group lists resolution, format, size and folder, highest resolution first, marked **Keep**. Nothing is ticked: tick what should go, or use **Select All Extras** and **Select None**. A group's **Compare** button opens it in Compare; **Done** brings you back with the dismissed ones ticked. **Move to Trash…** asks first and skips any file that changed since the search. The receipt line then offers **Undo Ctrl+Z**, which puts the files back (on an open Table board too). Finding resized and converted copies needs the visual-search index; without it, only exact copies are found.

Type `below 4k` (or `<1080p`) in search to find low-resolution images; `4k` finds images of at least 3840×2160 in either orientation.

**Real detail.** An image upscaled earlier can have 4K pixels but only 1080p of detail. In the background Sharpr estimates how much detail each image really holds, shown in Info ("Real detail ≈ 1920×1080 · looks upscaled"). Images with too little texture say "can't tell", and images under about 1120 pixels on the short side are too small to measure. Type `upscaled` (or Sort and Filter → Looks Upscaled) for images whose detail is clearly below their pixel size; `4k upscaled` finds fake 4K. Sort and Filter → Real Detail puts the lowest detail first. AI upscalers that invent new fine detail can come out as full detail.

## Replace Originals

For upscales or edits made outside Work, right-click a folder or bucket in the sidebar and choose **Replace Originals From This Folder…** or **Replace Originals From This Bucket…** (not offered on disabled folders or empty buckets). Inside a Workbench, use Send Home instead. Sharpr finds each new image's original through the visual-search index: only a strong match (a resized, converted or lightly cropped version of the same picture) is proposed. When several images could be the original, you choose. Images with no strong match are listed with the reason, and **Pick original…** reviews one beside its closest images, each labelled **weak match**; nothing is ever paired for you.

The review is Compare in replace mode. Captions read **ORIGINAL** and **UPGRADE** with each file's name, so you always know which is which; **Replace** stays off until both previews have loaded. **Replace R** chooses the upgrade, **Skip S** leaves both, **Keep Both B** keeps both where they are, and **Ctrl+Z** goes back one image. **Done Esc** ends the review early; images not reached are skipped.

Nothing changes until you confirm the list at the end. Each upgrade then moves into its original's folder under the original's name with its own extension (`sunset.jpg` becomes `sunset.png`), takes over the original's buckets, and the original goes to the system trash. **Undo** on the receipt line puts the files, their places and their buckets back. Files that changed after the preview are skipped, and so is a pair on another drive. If Wallslæd is running, its favourites and "never show" choices follow the file.

## ComfyUI Bridge

If you run ComfyUI on this computer or another one on your network, Sharpr can send it an image and collect the result. It is off by default, and it accepts only `http://` addresses on this computer or your local network. The Flatpak has no network access, so the bridge needs the native build.

- In ComfyUI, export a workflow in API format (Workflow → Export (API)) into `~/.config/sharpr/comfy-workflows/`. Each file becomes one preset.
- In Preferences → **ComfyUI Workbench Bridge**, turn on **Enable LAN ComfyUI Bridge** and enter the server's address. **Test** checks the connection; **Open Folder** opens the presets folder.
- Right-click an image or a Table card and choose the preset under **ComfyUI Preset**.

The receipt line shows progress with **Cancel**, then the saved file with **Open**. Results land in the image's Workbench, in a subfolder named after the preset; for an image outside Work, Sharpr makes the Workbench `Work/<image name>/`. The image you sent is never changed. Compare the result and use Send Home as with any other edit.

Sharpr finds the nodes to fill in by itself when the workflow has one `LoadImage` and one `SaveImage`. Otherwise, title the nodes in ComfyUI: `SHARPR_INPUT`, `SHARPR_MASK`, `SHARPR_OUTPUT` and `SHARPR_SEED`. A file `<workflow>.preset.json` beside the workflow can set its label, output subfolder and node numbers.

**Clean.** A preset that needs a mask, such as logo removal, first opens the image with a **CLEAN** bar. Cover what should go with **Box R** or **Brush B** (`[` and `]` change the brush size), then **Run Enter**. **Undo Ctrl+Z** takes back the last stroke, **Clear** all of them, and **Cancel Esc** leaves without sending anything.

## Export And Crop

Select images and press Ctrl+E, or choose **Export…** on the image menu. **Format** starts at **PNG**, with **WebP** and **Original** as alternatives; WebP offers lossless (the default) or a lossy quality. Choose the folder (**Wallpapers** is one click), and optionally **Fit Within** a size such as 3840×2160, which only shrinks larger images. Progress shows on the receipt line with **Cancel**, which keeps finished images and leaves no partial file. Each copy has a unique name; originals never change.

**Precision and colour.** PNG keeps 8/16-bit samples, transparency, compatible ICC profiles and PNG colour chunks; pixels are saved upright. JPEG XL, AVIF and HEIC colour-profile metadata is not copied, and AVIF/HEIC decode at 8-bit. PNG cannot hold floating-point/HDR values and says so rather than quantizing them. WebP is 8-bit and drops colour profiles. Original JPEG, AVIF and HEIC outputs are re-encoded at maximum quality.

**16:9 Guide** (Ctrl+G) outlines the largest 16:9 area over the image and dims the rest. Drag a corner to resize it or its outline to move it. While it shows, Crop Copy of the viewed image starts on the guide. Both the guide and a 16:9 crop start on the subject when it clearly sits to one side. The guide changes no files.

**Crop Copy…** (Ctrl+Shift+G) crops in the viewer at full size. The bar shows **CROP**, the aspect, live pixel dimensions, the format, the destination, **Cancel Esc** and **Save Copy Enter**. Drag the selection or its corners, or use the arrows to move it, Shift+arrows to resize it, and Alt for ten steps at a time. **C** centres the selection without changing its size. Save Copy writes the selected full-resolution pixels to the export folder without resizing.

**Bars and borders.** Sharpr notices plain bars or a border around a picture. Info then shows the size of the content inside, and Crop Copy starts on that content unless the 16:9 guide is showing. Type `bordered` in search to find these images, or `-bordered` to leave them out.

## File Actions

**Copy Files (Ctrl+Alt+C)** puts the selected files on the clipboard. For a move within Sharpr, use **Cut Files (Ctrl+X)**. Cut images dim until you press Escape, replace the clipboard, or move them. Open an enabled library folder and press **Ctrl+V**. Other applications receive copies only.

Drag images to a folder to copy them, to a bucket to add membership, or to a Workbench to open Send to Work. Hold the drag over the Library button to reveal hidden destinations. Files from the file manager must already be in an enabled library folder. Use the folder itself as the destination instead of a filtered search.

**Rename… (F2)** opens with the name selected, ready to type over; the extension stays as a chip beside it (click the chip to change it too). **Duplicate (Ctrl+D)**, **Copy to Folder…** and **Move to Folder…** never replace an existing file: new files get free names such as `name (copy)`. Rename and Move carry bucket membership with the file. **Copy Image (Ctrl+C)** prepares the full image in the background. **Move to Trash (Delete)** moves files to the system trash with **Undo Ctrl+Z** on the receipt line; nothing in a disabled folder is touched.

## Preferences And Help

Preferences holds the library roots, the graphics-card indexing setting and the ComfyUI bridge. Library Overview holds counts, indexing progress and the model folder. Main Menu → Help offers the Keys Sheet, this guide, About, and the legacy tag maintenance tools.
