# Switches

Every `VICTORY_...` switch is described in a comment where the code reads it. The launcher's full set is in
`scripts/play-foxhound.ps1`; these are the ones this project added or changed.

| Switch | Default | What it does |
|---|---|---|
| `VICTORY_ALIAS_VIEW=1` | off | Shares one view per texture alias with a per-entry generation. (By Dastano, PR #13; adapted here: `texture_alias_views` in `descriptor_layout.rs`.) |
| `VICTORY_AMBIENT=<0..1>` | `0.8` | Multiplies the ambient light of every lit pass (the `Ambient` cbuffer field). 0 makes dark scenes dark, 1 changes nothing. |
| `VICTORY_AWAY_LIMIT=<bytes>` | on, ≈ the budget | Caps the memory the layer holds while the window is unfocused or hidden. The launcher's `AwayLimitMB`. 0 switches the cap off. |
| `VICTORY_AWAY_UNLOAD=0` | on | With the window unfocused, releases textures and geometry the program has not touched for a while. 0 keeps everything. |
| `VICTORY_BUDGET=<MB>` | none | Overrides the layer's guess at the card's video memory. |
| `VICTORY_BUFFER_POOL=<0\|1>` | `1` | Places the host's small buffers as placed resources in pooled heaps instead of one committed resource each: CPU-mapped buffers of up to 4 MiB in 16 MiB heaps of the PC's memory, device-local buffers of up to 1 MiB in 4 MiB heaps of the card's. Slots are sub-allocated with taken/ever-used bitmasks, given back when a buffer's last reference goes, and used again after a 2.5 s rest so in-flight work is not overwritten; reused CPU-mapped slots are zeroed again, fresh card heaps need none (D3D12 zero-initializes them). Empty blocks past a spare cap are given back, the card's at once under memory pressure, and no new card block is made while the budget's seven tenths are in use. 0 makes every buffer a committed resource, as before. |
| `VICTORY_BUFFER_POOL_MAX_SHARED_MB=<MB>` | `4` | Caps the size of a CPU-mapped buffer served from the pool; bigger ones fall back to a committed resource. Clamped to the 16 MiB block. |
| `VICTORY_BUFFER_POOL_MAX_CARD_MB=<MB>` | `1` | Caps the size of a device-local buffer served from the pool; bigger ones fall back to a committed resource. Clamped to the 4 MiB block. |
| `VICTORY_BVH_BUILDER=1` | off | Experimental software ray tracing: builds the acceleration structure on the host and runs the program's traversal shaders through the translator. Slow, and the picture is wrong today (no ray queries in the shaders, so no reflection or shadow rays); see *What is and is not here*. |
| `VICTORY_CARD_STEPS=<0..2>` | `1` | Splits the copy plan between the card and the host. 2 copies only what the card has to wait for. |
| `VICTORY_CARD_AWAKE=<0..1>` | `1` | How much of the card's copy pipeline stays alive while the window is unfocused. 0 frees it completely. |
| `VICTORY_CARD_REHASH_RUNS=<0..1>` | `1` | Rebuilds the card's own copy of each run on every change instead of reading it back from the host. |
| `VICTORY_COARSE_COPY=1` | off | Copies textures on a 2 KiB grid instead of per row, so the copy unit can run wide. Slower on most cards (more bytes moved); it was a win on one 8 GB tester card. |
| `VICTORY_COPY_BATCH=<count>` | `32` | Copies submitted per batch. A low count can leave the copy unit waiting; a high one costs host time. |
| `VICTORY_COPY_WORKER=<count>` | `2` | Host threads copying into the card. More helps when the CPU has threads to spare; 0 copies on the calling thread. |
| `VICTORY_D3D12_DRED=<off\|light\|full>` | `light` | The D3D12 Device Removed Event Data: what is recorded when the card's device is lost. `full` costs memory and time on every failure. |
| `VICTORY_D3D12_MESSAGE_TIMEOUT=<ms>` | `0` (off) | Lets the debug layer return from a callback after this long instead of waiting forever. Only with `VICTORY_DEBUG_LAYER=1`. |
| `VICTORY_DEBUG_LAYER=<0\|1>` | `0` | Runs with the Windows D3D12 debug layer on, so its messages are logged. It is a development aid: it slows the program down and is not a supported configuration. |
| `VICTORY_DEDICATED_UPLOAD_POOL=<count>` | `16` | How many small dedicated upload buffers stay in reserve for reuse. Raising it trades a little idle memory for fewer buffer allocations. |
| `VICTORY_FIT_BARS=<0\|1>` | `1` | In fullscreen, keeps the picture's shape with black bars when the monitor's shape differs. 0 stretches to the full panel. |
| `VICTORY_FPS=<fps>` | none | Caps the frames presented per second. 0 or unset presents as fast as the program runs. |
| `VICTORY_HEAP_CHUNK=<bytes>` | `256 MiB` | The size of the device-local heap the scratch buffers are carved from. |
| `VICTORY_HI_Z_CLEAR=<0\|1>` | `1` | Clears the depth buffer's mip chain before a frame that will not write every pixel. It has to: the card refuses a draw onto a depth target whose contents were never written, and the program's own clears do not cover the mips. 0 turns the clear off, which is faster but risks the refusal on frames the program draws only in part. |
| `VICTORY_JOIN_COPIES=1` | off | Gathers the copies of a frame into fewer, wider ones on the host. |
| `VICTORY_JOIN_PARTS=<count>` | `1` | How many host threads gather the copies in parallel. 8 measured fastest on a 32-thread CPU. |
| `VICTORY_LDS=<0\|1>` | `1` | The local data share (LDS), the console GPU's per-compute-unit scratch memory, as real GPU memory the host can read and write, instead of as bytes in the translation. 0 keeps the host-side array. |
| `VICTORY_LDS_ATOMICS=<0\|1>` | `1` | Lets the compute shaders atomic-add into the host-side local data share, and reads it back when the card writes it. With `VICTORY_LDS=1` the share is GPU memory and an atomic add to host memory would trap the program, so this has to stay 1 there. |
| `VICTORY_LDS_FIRST_INIT=<0\|1>` | `1` | Writes the first thread's value into each local data share slot without an atomic read-modify-write, when the program guards the init so that only one thread does it. One atomic per slot less per dispatch. |
| `VICTORY_LDS_LOOP_ATOMICS=<0\|1>` | `1` | Lowers a compute shader's atomic inside a loop to a plain add. The program's loops accumulate into local slots no other thread touches, so the atomicity was never needed; a barrier before the read keeps the writes visible. |
| `VICTORY_LDS_BOUNDS=<0\|1>` | `1` | Bounds-checks every access to the local data share against the slot the program's own thread mapping picked, and traps the rest. An out-of-range access used to be silently dropped, which loses writes; trapping says so instead. |
| `VICTORY_LEAVE_OUT=<hex>` | none | A comma-separated list of BLAKE3 digests the first 16 bytes of which name shader programs to leave out of the translation (see *Known issues*). |
| `VICTORY_LODS_PRESERVE=1` | off | Keeps the copies of the lower mip levels of the textures the program reads every frame, instead of dropping them and reading them back from the host when it draws them. |
| `VICTORY_MARK_KEY` | on | F8 while playing saves the shown frame to `%LOCALAPPDATA%\foxhound\marks` and names it in the log, so a fault can be tied to a frame. |
| `VICTORY_MAP_THREADS=<count>` | `0` (one per map) | How many host threads may be inside the translation's map handling at once. The default gives every thread its own; a low number serialises them. |
| `VICTORY_NO_CLEAR=1` | off | Stops the layer clearing each render target before the program draws over all of it. The program's own draws do not cover the whole surface, so the part they miss keeps what was there before. |
| `VICTORY_PRESSURE_RELATIVE=<0\|1>` | `0` | With `VICTORY_SHARED_PRESSURE=1`: whether "low on memory" means the PC's own lowest free share ever seen, or this run's. The launcher's default keeps the low-water mark of the run. |
| `VICTORY_RECORD_AT=<second>` | none | Where in the run the capture starts (a whole number of seconds). The layer captures whatever it draws while `VICTORY_RECORD=1` is set, so with no frame counter to go by this is how you skip what you do not want. |
| `VICTORY_RECORD_LIMIT_S=<seconds>` | `20` | How long the capture of the card's memory is given before it is called off, so a frame that cannot be captured ends the recording instead of the program. |
| `VICTORY_RELAY=<0\|1\|2>` | `0` | How a buffer the card wrote is brought back for the host to read. 1 copies it through a staging buffer, 2 maps it in place. |
| `VICTORY_RELAY_COPY=<0\|1>` | `1` | With `VICTORY_RELAY=1`: whether the host's own copy is read back into the card's buffer at the same time. |
| `VICTORY_RESIDENT_SET=<MiB>` | none | Caps how much of the working set the layer keeps resident. 0 turns the cap off. |
| `VICTORY_SHARED_PRESSURE=<0\|1>` | `1` | Reads how much memory the whole PC is short of and lowers the layer's own budget by that share. |
| `VICTORY_SHOW_AFTER=<seconds>` | `0` (wait forever) | How long a frame may stay hidden after the window is shown before it is drawn again. |
| `VICTORY_SKIP_PIPELINES=<none\|all\|depth>` | `none` | Leaves pipeline stages uncompiled. `depth` drops the program's own depth pre-passes, which removes a draw call and a depth read per mesh; the depth test is still done, it just comes from the main pass. |
| `VICTORY_STREAMLINE_DIR=<folder>` | none | Where the Streamline SDK is unpacked (NVIDIA DLSS). Without it, DLSS stays off; the launcher's **Streamline folder** row sets the same thing. |
| `VICTORY_TEXTURE_NO_WAIT=1` | off | Presents a frame as soon as the copies it needs are submitted, instead of waiting for them to finish. |
| `VICTORY_TEXTURE_STAGE_MS=<ms>` | `500` | How long a texture may sit in the staging cache before it is copied into the card's memory. |
| `VICTORY_TITLE_PRIORITIES=1` | off | Compiles pipelines in the order the program draws them, and draws the programs it has already compiled while the rest are still being made. |
| `VICTORY_UNDER_WIDE=<0\|1>` | `1` | Compiles the water shader's wave32 programs for four lanes per thread instead of two. |
| `VICTORY_UNLOAD_CACHE=<0\|1>` | `0` | Releases the whole of the layer's cache when the window is unfocused, instead of only what the program has not touched for a while. |
| `VICTORY_UPLOAD_AHEAD=<bytes>` | `0` (half the heap) | How far ahead of the card the host copies the program's buffers into device memory. |
| `VICTORY_UPLOAD_BATCH=<bytes>` | `16 MiB` | How much is copied per batch when the host fills the card's memory. |
| `VICTORY_VULKAN=1` | off | Presents through a Vulkan swapchain instead of DXGI (for running under Proton or Wine). |
| `VICTORY_VRAM_LIMIT=<MB>` | the card's memory | Caps how much of the card's memory the layer may use. 0 lifts the cap. |
| `VICTORY_WIDE_BACK=1` | off | Runs the wide wave64 programs of the post-processing at four lanes per thread. |
| `VICTORY_ZCUT_MAX=<bytes>` | `8 MiB` | The largest buffer a depth cut-off can be read back from. Bigger ones leave the depth cut-off off, which draws what should have been hidden. |