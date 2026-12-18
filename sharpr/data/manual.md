# Sharpr Manual

Sharpr is a fast, offline image curation instrument for Linux: find, judge, sort and prepare wallpaper-grade images. Visual search runs a model on your own computer, from files you install yourself; its managed runtime uses loopback only. The one thing that can reach another computer is the ComfyUI bridge, which is off until you turn it on and talks only to a server on your own network. The original of every picture you edit is kept, and nothing is deleted except by moving it to the system trash when you ask.

Every key is listed in the Keys Sheet: press **Ctrl+?** (or Main Menu → Help → Keyboard Shortcuts). It opens on the keys of the mode you are in, and typing filters it.

## Library And Filmstrip

A library is one or more root folders. Main Menu → Library → **Open Library Root…** chooses the first root, keeping your benches and known files; **Add Library Root…** adds another (Preferences → Library Roots does the same). Each root is a top-level entry in the sidebar, its folder icons in the root's own colour. Right-click a root → **Remove from Library** takes it out while another root remains; its files stay untouched on disk, and your benches remember them.

Choose a sidebar folder to load its images, including those in its subfolders. Right-click a folder → **Disable Folder** to leave it out of every scan, search, index and file action; **Enable Folder** brings it back. Thumbnails decode in the background, with visible images first.

**F9** shows or hides the Library. When space is tight it opens over the image. Drag the divider or Tab to it and use the arrow keys. Shift makes larger steps, Home and End go to the limits, and Enter or a double-click restores the default width.

The **breadcrumb** above the viewer says where you are, from the library root down, or the bench. Click a step to go there; when the window is narrow, the steps that do not fit are in the **…** menu. Click the last step, or press **Ctrl+L**, to go anywhere by name: type part of a folder or bench name, choose with ↑ and ↓, and press Enter. Each result shows the path it sits in, so two folders of the same name can be told apart. Before you type, the list starts with the places you were in last.

**Back** and **Forward**, beside the breadcrumb, go through the places you opened. The mouse's back and forward buttons do the same. A place comes back as you left it: the image you were viewing, the selection, the scroll position, the sort order, and the search if one was running. Sharpr forgets them when it closes.

Click an image to view it. Ctrl-click toggles a mark without changing the preview. Shift-click selects a range from the last clicked image. Ctrl+Shift-click adds a range. Drag from the edge of the filmstrip or the empty area below the images to draw a selection box. Drag a marked image to take the whole group with you.

Use ↑ and ↓ to browse. Hold Shift to extend or shrink the selection, or Ctrl to move focus without changing the marks. Ctrl+Space toggles the focused image. Ctrl+A selects all loaded images.

The **selection bar** under the filmstrip shows how many images you marked and what you can do with them: **Upscale**, **Export** and **Compare**, each with the number it will act on. Even with one mark, Export, Delete and Add to Bench use that image. With zero marks those shortcuts have no target. Press Esc to return to the preview. **Compare** appears from two images. **Table** stays at the top of the filmstrip.

The corner readout appears on pointer movement: resolution and format, the below-4K hint, and the benches it is on. Hover expands that same card into Info; leaving collapses it. Click or Ctrl+I pins it; Escape closes it. Right-click the large image for the same menu as the filmstrip; Shift+F10 or Menu opens it from the keyboard, also in fullscreen.

| Key | Action |
| --- | --- |
| Alt+← / Alt+→ | Previous / next image |
| Ctrl+L | Go to a folder or bench by name |
| Alt+Shift+← / Alt+Shift+→ | Back to the last place / forward again |
| Scroll | Zoom in / out at the pointer |
| Ctrl+0 | Fit the image to the viewer |
| Ctrl+F, or start typing | Search: describe images, or type filters such as 4k, png, 16:9 or upscaled |
| Ctrl+B / Ctrl+Shift+B | Add to a bench / to the last bench again |
| Ctrl+Shift+C | Compare the selection |
| Alt+T | Put the folder, bench, search or selection on the Table |
| Ctrl+A | Select all images shown |
| Shift+↑ / Shift+↓ | Extend or shrink the selection (Ctrl+Shift adds) |
| Ctrl+↑ / Ctrl+↓ | Move focus without changing the selection |
| Ctrl+Space | Toggle the focused image in the selection |
| Ctrl+E | Edit the picture |
| Ctrl+Shift+E | Export the selection |
| Ctrl+I | Image info |
| Ctrl+Z | Undo the action on the receipt line, while it shows |
| F9 | Show or hide the Library sidebar |
| Double-click or F11 | Fullscreen presentation |
| Escape | Close Info, then search, then the selection, then fullscreen |
| Delete | Move the selection to the trash; on a bench, take it off the bench |
| Shift+Delete | Move the selection to the trash, on a bench too |

**The receipt line.** What an action did appears in one line at the foot of the viewer, for example `Added 3 images to Lakes   Undo Ctrl+Z   ·12s`. Its buttons act on that action; while it shows, **Ctrl+Z** in Browse runs its Undo and **Ctrl+Shift+O** its Open, when it has one. The countdown says how long Undo stays. When it is gone, it is gone: Ctrl+Z never reaches back to an older action. Long jobs, such as an export or moving many files, show their progress there with **Cancel**. **×** dismisses it.

## Visual Search

Start typing anywhere, or press Ctrl+F, and describe what you are looking for: `mountains at dusk`, `woman on a sofa`, `watercolor`. Search covers the current folder or bench unless **Whole library** is on. Images whose file names contain the words and every strong visual match come first, together, in the sort order you chose. **Show More** adds weaker matches below them, closest first, 200 at a time. With no strong match, the closest 200 show at once, closest first. The line under the search box says how well the results match and how much of the library is indexed ("4,210 of 5,812 images indexed"); "Only weak matches" means the words may not fit anything there. Weak matches are never shown as if they were good ones.

Filter words such as `4k`, `png` or `16:9` become chips and narrow the results first. Put `-` in front of a word to leave things out: `tower -water` finds towers without the images that look most like water (and files named after it), `-png` leaves out PNGs, and `-16:9` leaves out 16:9 images. Each becomes a "Not …" chip when you type a space after it or press Enter; click it to edit it as text again. A minus word leaves out the tenth of the library that looks most like it; two minus signs (`tower --water`) leave out the 30% most like it, at the cost of hiding some good results too.

**Keep a search.** **Save…** in the search box keeps the words and filters under **Searches** in the sidebar, with a name you choose. Open it there and it looks through the whole library again, so pictures added since are found too. Right-click a saved search to rename or delete it; the pictures it finds are not touched.

**Show Similar** (Ctrl+Shift+S, or the image menu) finds the pictures that look like that one, over the folder or bench you're in or the whole library when **Whole library** is ticked. A "similar to …" chip shows the image, which comes first. **Exact** lists versions of the picture: copies, and resized, converted, cropped or edited ones. **Close** adds the nearest pictures, at least a dozen, and whole series that stand out, such as bursts and AI variants. **Similar** (the default) lists every other picture closest first, 200 at a time. Info says how many pictures across the library stand out as close to the image, such as "6 close images"; click it for Show Similar at Close over the whole library.

With several images selected, the image menu offers **Show Similar to N Images**: pictures close to the group as a whole. Right-click a bench → **Find More Like This Bench…** does the same with its images, over the whole library, leaving out the ones already in it.

**Sorting by look.** Three entries in the Sort and Filter menu order the images you are viewing by what they show. **Distinct First** puts the most different pictures first, so near-repeats and series fall to the end. **Least Alike** starts with the images that fit the others least, to find what doesn't belong on a bench. **Brightness** orders them by how light or dark they are. The first two need the visual-search index.

Visual search needs the EmbeddingGemma 2 model, installed once into the model folder shown in Main Menu → Library → Library Overview…, which also shows indexing progress and can rebuild the index. Indexing runs in the background at the lowest priority, on the graphics card when a GPU build is installed (Preferences → Use Graphics Card): about 20 minutes for 6,000 images, against several hours on the processor. Until the model is installed, or before any images are indexed, search matches file names only and says so.

## Benches

A **bench** is a named list of pictures you are working on or want to keep together. The pictures can be anywhere; putting one on a bench moves and copies nothing. Use it to sort by hand: view it in the filmstrip, spread it on the Table, edit its pictures, or compare them. A bench remembers each image by its content, so it keeps it after the file is moved or renamed outside Sharpr.

Add the selection with **Ctrl+B** or by dragging it onto a bench in the sidebar; **Ctrl+Shift+B** adds to the last bench again. To keep search results, click **Add to Bench…** under the search box: with images selected it adds those, otherwise it offers the strong matches or everything shown. **Delete** takes pictures off the open bench, with Undo, and leaves the files where they are; **Shift+Delete** moves the files to the trash. Right-click a bench to rename it, change its colour, open it on the Table, or delete it (its pictures stay).

**Undecided** is a bench that fills itself. It holds every picture with a new version you haven't chosen or dropped yet, and it disappears when there are none. Delete takes a picture off it and keeps its versions.

Buckets from earlier versions are benches now. A bucket that was inside another is a bench of its own, and both keep the pictures they showed. When opening an older library, **Preparing library…** may appear while Sharpr backs up and upgrades its lists in the background. If that fails, the receipt line explains why: browsing stays available and the benches stay off until the upgrade succeeds. Tags are retired: Main Menu → Help → Library Maintenance → **Turn Tags into Benches…** offers each old tag as a bench, and **Remove Old Automatic Tags…** clears the format and resolution tags Sharpr once added (a backup is made first).

## Edit

Press Ctrl+E, or right-click a picture and choose **Edit**. The picture stays where it is and the tools open beside it. The filmstrip keeps working: choose another picture, or press Page Up and Page Down, to edit that one.

**Shape.** **16:9** (D), **Phone** for a Galaxy S25 (P), **Free** (F) and **More** choose a crop; choosing the same one again removes it. Drag the selection or its corners, or use the arrows (Shift resizes, Alt takes ten steps). X turns the selection on its side, `[` and `]` turn the picture, H flips it, C centres the selection, and **Straighten** levels it; double-click the word to set it back to 0. Scroll zooms, and dragging outside the selection moves the view. Hold M to see the original.

**Save** (Ctrl+S) changes the picture in its own folder. Its original is kept first, in **Sharpr Originals** in your Pictures folder, and stays there until you remove it yourself. Open the picture in Edit again and the whole original is still there around your crop, so you can change it without losing quality. **Restore original** puts the exact original file back. Ctrl+Enter saves and opens the next picture with the same shape.

**The big button says what it will do.** With a phone shape it makes a new picture in **Wallpapers for Phone** and leaves this one alone; **Replace instead** saves over it. **Save copy…** (Ctrl+Shift+E) makes a separate file anywhere. PNG, JPEG and WebP can be saved in place. For other formats, animations and a few special files, the button offers a copy and says why.

**Nothing is dropped silently.** Leaving a changed picture asks: **Save**, **Discard** or **Keep editing**. A shape Sharpr suggested and you never touched doesn't ask. Undo (Ctrl+Z) steps back through your changes, and just after a save takes the save back.

**Light and colour.** Seven sliders, each from −100 to 100, show their effect as you drag: **Brightness** (darker or brighter), **Contrast** (flatter or stronger), **Highlights** (only the bright parts), **Shadows** (only the dark parts), **Warmth** (bluer or warmer), **Colour** (greyer or more vivid) and **Sharpen** (crisper edges, from 0). Hold M to compare with the original. To give other pictures the same look, press **Copy** (Ctrl+Shift+C) and then **Paste** (Ctrl+Shift+V) on another picture in Edit, or mark pictures in the filmstrip and choose **Paste Light and Colour** from the right-click menu. That saves each one with its original kept, and one Undo takes them all back.

## Versions

The row under the picture in Edit shows its **Original**, the one that is **In the folder**, and every other version of it. Click one, or press **V**, to see it. Nothing changes in the folder until you press **Use this version**; what was there before stays in the row. **Keep as version** puts the shape or look you are trying aside without touching the folder, and **Remove version** takes one out of the row.

A version can come from:

- **AI on your server.** The presets of your ComfyUI server, such as an upscaler. One that needs to know what to change lets you paint it on the picture first, with **Box R** or **Brush B** (`[` and `]` change the size), then **Run Enter**. You can go on with other pictures meanwhile.
- **Another program.** **Open** makes a copy and opens it in Krita, GIMP or a program you choose. Each time you save there, the result appears in the row, also if Sharpr was closed. Press **Done with it** when you are finished.
- **A file.** Drop a picture on the row, or use **Add a file…**.
- **A picture you already have.** Right-click an image you edited elsewhere and choose **Link as Version of…**. Sharpr suggests the pictures it looks most like; pick the original, or use **Choose File…**. Both files stay where they are.

A new version you haven't used or dropped puts its picture on the **Undecided** bench, so you can find it later.

**Many at once.** Mark pictures and press **Upscale** in the selection bar. They go to the server one at a time, and the rest of Sharpr stays usable; the queue goes on after a restart. When results are ready, the receipt line offers **Review**: the picture now on the left, the result on the right. **K** keeps a result, **X** drops it, **S** switches between split and side by side, **Z** zooms to 100%. **Save kept** (Ctrl+S) then puts what you kept in the folders, with every original kept and one Undo for all. Leave with Esc whenever you like; your answers stay.

**Pictures from the old Edit Bench** are where it put them, in **Sharpr Edits** or **Work** in your Pictures folder. They are ordinary folders now: browse them, or link an edit to its original with Link as Version of….

## Table Mode

The Table is a zoomable, pannable dark canvas for sorting images into piles. Press **Alt+T**, click **▦ Table** on the filmstrip's bar, use Main Menu → View → Table, or choose **Open on Table** on a folder or bench. With two or more images selected it takes those; otherwise the folder, bench or search results you are looking at. The sidebar and filmstrip step aside; **Done** (Escape or Alt+T) brings everything back as it was.

The bar names the board and says whether its layout is kept: a whole bench with no search on shows `saved` (or `saving…`, `loading…`, `save failed`); anything else is a `session` board, kept until another board opens or Sharpr quits.

- **Move around:** scroll to zoom at the pointer; Ctrl+drag pans from anywhere, as do dragging empty space and the middle button. **Fit 0** shows everything, **F** zooms to the selection or pile, **Map M** shows a minimap.
- **Select:** click a card, Ctrl-click to add, Shift+drag to lasso, Ctrl+A for all. Arrow keys move between cards and pile heads; Shift+arrows extend the selection.
- **Piles:** drag a card onto another card or a pile, or press **Make Pile G**. A pile's header has its name and a **⋯** menu; **Pile ▾** on the bar offers the same for the focused pile: **Zoom to Pile F**, **Fold / Unfold C**, **Rename Pile… F2**, **Compare Pile**, **Save Pile as Bench… Ctrl+B** and **Explode Pile ⇧G**. Piles belong to the board; only Save Pile as Bench makes a bench.
- **Arrange ▾:** **Auto-Group Loose Cards A** groups cards not in a pile by similarity and leaves your piles alone; **Tidy T** lines things up; **Explode All Piles** dissolves them. A new bench board starts grouped by similarity, sometimes with a suggested pile name (`~ Mountain dawn`), never written to your images.
- **Arrived:** files that appear while the board is open, or that a saved layout doesn't know, wait in the **Arrived** tray at the top right. **Place All** puts them at the view's centre; **Place as Pile** puts them there as one pile; click a row to peek at it.
- **Undo:** Ctrl+Z and Ctrl+Shift+Z undo and redo layout changes only, and say what they undid. A file action (trash, rename, taking off a bench) has its own **Undo Ctrl+Z** on the receipt line, which you click while on the Table.
- **Cards:** right-click a card for **Peek Space**, **Edit Ctrl+E**, your AI presets, **Link as Version of…**, **Export…**, **Compare**, **Show Similar**, **Add to Bench… Ctrl+B**, **Rename… F2** and **Move to Trash**. On a bench, **Delete** takes cards off it and **Shift+Delete** trashes them; on any other board Delete trashes them. On a pile Delete does nothing (⇧G explodes a pile). **Ctrl+B** on cards adds them to a bench, even inside a pile; on a focused pile head it saves the pile as a bench. Right-click empty canvas for Fit, Tidy, Auto-Group, Explode All, Place Arrived and Map.

Compare from the Table (Ctrl+Shift+C on two to fifty cards, or a pile's Compare) comes back to the same board with the survivors selected.

## Peek

**Space** on a focused card shows it at full resolution over the board. The bar along its foot reads, for example, `tower.png · 3840×2160   Fit 100 200 400   ‹ ›   Esc`: the zoom buttons (or keys **0**, **1**, **2**, **4**) set the scale, **‹ ›** (or ← →) step to the previous or next card, and **Esc** or Space closes it. Tab reaches every control on the bar. The Arrived tray hides while you peek.

## Compare

Select two to fifty images, then press Ctrl+Shift+C, click **Compare** on the selection bar, or choose **Compare N** on the image menu. Compare shows them two at a time, in filmstrip order, and never changes files.

- **Side by Side**, **Split**, and **Flip** change how the pair is shown. In Split, drag the divider. In Flip, **Space** switches between the two, and only the shown image's caption appears. Space also switches to Flip from the other modes.
- Each image's **caption** sits in its outer corner: the filename, then resolution, format and file size. The resolution of the image with more pixels is marked in the accent colour.
- **Zoom:** scroll to zoom at the pointer, drag to pan, double-click for 100% or back to fit. **Linked zoom** (on by default) keeps both images on the same region, even at different resolutions.
- **Choose** from the thumbnail row under the pair, shown while three or more images remain: click a thumbnail's **L** or **R** half, or Tab into the row, move with the arrows and press **L** or **R** (**Enter** shows it on the right).
- **← Keep Left** or **Keep Right →** keeps that side and dismisses the other image; the next candidate takes its place. These choices never trash files. **Undo Ctrl+Z** brings back the last image dismissed. When one image is left, a line says so.
- **Done Esc** returns to where you came from (browsing, the Table or Find Copies) with the images you didn't dismiss selected.

The side panels make way while Compare is open, and file actions are off. An image that can't be read shows its error in its own half and can't be kept.

## Copies And Resolution

Main Menu → Library → **Find Copies…** looks among the images in view (the open folder, bench, or search results) and finds exact copies and resized or converted copies of the same picture, such as a 1080p JPEG of a 4K PNG. Crops, mirrored versions and merely similar pictures don't count. Each group lists resolution, format, size and folder, highest resolution first, marked **Keep**. Nothing is ticked: tick what should go, or use **Select All Extras** and **Select None**. A group's **Compare** button opens it in Compare; **Done** brings you back with the dismissed ones ticked. **Move to Trash…** asks first and skips any file that changed since the search. The receipt line then offers **Undo Ctrl+Z**, which puts the files back (on an open Table board too). Finding resized and converted copies needs the visual-search index; without it, only exact copies are found.

Type `below 4k` (or `<1080p`) in search to find low-resolution images; `4k` finds images of at least 3840×2160 in either orientation.

**Real detail.** An image upscaled earlier can have 4K pixels but only 1080p of detail. In the background Sharpr estimates how much detail each image really holds, shown in Info ("Real detail ≈ 1920×1080 · looks upscaled"). Images with too little texture say "can't tell", and images under about 1120 pixels on the short side are too small to measure. Type `upscaled` (or Sort and Filter → Looks Upscaled) for images whose detail is clearly below their pixel size; `4k upscaled` finds fake 4K. Sort and Filter → Real Detail puts the lowest detail first. AI upscalers that invent new fine detail can come out as full detail.

## Replace Originals

For upscales or edits made outside Sharpr and saved in ordinary folders, right-click a folder or bench in the sidebar and choose **Replace Originals From This Folder…** or **Replace Originals From This Bench…** (not offered on disabled folders or empty benches). Sharpr finds each new image's original through the visual-search index: only a strong match (a resized, converted or lightly cropped version of the same picture) is proposed. When several images could be the original, you choose. Images with no strong match are listed with the reason, and **Pick original…** reviews one beside its closest images, each labelled **weak match**; nothing is ever paired for you.

The review is Compare in replace mode. Captions read **ORIGINAL** and **UPGRADE** with each file's name, so you always know which is which; **Replace** stays off until both previews have loaded. **Replace R** chooses the upgrade, **Skip S** leaves both, **Keep Both B** keeps both where they are, and **Ctrl+Z** goes back one image. **Done Esc** ends the review early; images not reached are skipped.

Nothing changes until you confirm the list at the end. Each upgrade then moves into its original's folder under the original's name with its own extension (`sunset.jpg` becomes `sunset.png`), takes over the original's benches, and the original goes to the system trash. **Undo** on the receipt line puts the files, their places and their benches back. Files that changed after the preview are skipped, and so is a pair on another drive. If Wallslæd is running, its favourites and "never show" choices follow the file.

## ComfyUI Bridge

If you run ComfyUI on this computer or another one on your network, Sharpr can send it an image and collect the result. It is off by default, and it accepts only `http://` addresses on this computer or your local network. The Flatpak has no network access, so the bridge needs the native build.

- In ComfyUI, export a workflow in API format (Workflow → Export (API)) into `~/.config/sharpr/comfy-workflows/`. Each file becomes one preset.
- In Preferences → **ComfyUI Bridge**, turn on **Enable LAN ComfyUI Bridge** and enter the server's address. **Test** checks the connection; **Open Folder** opens the presets folder.
- The presets appear in Edit under **AI on your server**, in the right-click menu of images and Table cards, and, for a selection, behind **Upscale**.

The receipt line shows progress with **Cancel**. The picture you sent is never changed: the result comes back as a version of it (see Versions), and several wait in Review.

Sharpr finds the nodes to fill in by itself when the workflow has one `LoadImage` and one `SaveImage`. Otherwise, title the nodes in ComfyUI: `SHARPR_INPUT`, `SHARPR_MASK`, `SHARPR_OUTPUT` and `SHARPR_SEED`. A file `<workflow>.preset.json` beside the workflow can set its label, output subfolder and node numbers.

## Export And Guide

Select images and press Ctrl+Shift+E, or choose **Export…** on the image menu. **Format** starts at **PNG**, with **WebP** and **Original** as alternatives; WebP offers lossless (the default) or a lossy quality. Choose the folder the copies go to (**Wallpapers** is one click); the originals stay where they are. Optionally **Fit Within** a size such as 3840×2160, which only shrinks larger images. Progress shows on the receipt line with **Cancel**, which keeps finished images and leaves no partial file. Each copy has a unique name; originals never change.

**Precision and colour.** PNG keeps 8/16-bit samples, transparency, compatible ICC profiles and PNG colour chunks; pixels are saved upright. JPEG XL, AVIF and HEIC colour-profile metadata is not copied, and AVIF/HEIC decode at 8-bit. PNG cannot hold floating-point/HDR values and says so rather than quantizing them. WebP is 8-bit and drops colour profiles. Original JPEG, AVIF and HEIC outputs are re-encoded at maximum quality.

**16:9 Guide** (Ctrl+G) outlines the largest 16:9 area over the image and dims the rest. Drag a corner to resize it or its outline to move it. While it shows, Ctrl+Shift+G opens Edit with a 16:9 crop on the guide. Both the guide and a 16:9 crop start on the subject when it clearly sits to one side. The guide changes no files.

**Bars and borders.** Sharpr notices plain bars or a border around a picture. Info then shows the size of the content inside, and a crop in Edit starts on that content. Type `bordered` in search to find these images, or `-bordered` to leave them out.

## File Actions

**Copy Files (Ctrl+Alt+C)** puts the selected files on the clipboard. For a move within Sharpr, use **Cut Files (Ctrl+X)**. Cut images dim until you press Escape, replace the clipboard, or move them. Open an enabled library folder and press **Ctrl+V**. Other applications receive copies only. On a bench, pasting adds the pictures to it and leaves the files where they are.

Drag images to a folder to copy them, or to a bench to put them on it. Hold the drag over the Library button to reveal hidden destinations. Files from the file manager must already be in an enabled library folder. Use the folder itself as the destination instead of a filtered search.

**Rename… (F2)** opens with the name selected, ready to type over; the extension stays as a chip beside it (click the chip to change it too). **Duplicate (Ctrl+D)** (beside the original), **Copy to Folder…** and **Move to Folder…** never replace an existing file: new files get free names such as `name (copy)`. Rename and Move keep the file on its benches. **Copy Image (Ctrl+C)** prepares the full image in the background. **Move to Trash (Delete)** moves files to the system trash with **Undo Ctrl+Z** on the receipt line; nothing in a disabled folder is touched.

## Preferences And Help

Preferences holds the library roots, the graphics-card indexing setting and the ComfyUI bridge. Library Overview holds counts, indexing progress and the model folder. Main Menu → Help offers the Keys Sheet, this guide, About, and the legacy tag maintenance tools.
