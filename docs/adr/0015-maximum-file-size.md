# Maximum file size: 1 GiB

`CreateSpec` validation rejects specifications whose checked total layout size exceeds `MAX_FILE_SIZE = 1 GiB` before touching the filesystem. The largest RPi-Monitor profile is about 70 KiB, so 1 GiB leaves a wide margin while keeping absurd specifications from overflowing the layout on 64-bit targets or allocating huge files.
