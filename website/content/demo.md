---
title: Watch it run
description: One Markdown file run in the interpreter, built into a native executable and run again, in 38 seconds, with the commands and the exact output each one printed.
---

# Watch it run

<div class="video-embed">
  <video controls autoplay muted loop playsinline preload="metadata"
         poster="/assets/demo/midad-motion-16x9-poster.jpg" width="1920" height="1080">
    <source src="/assets/demo/midad-motion-16x9.mp4" type="video/mp4">
    Your browser cannot play this video. The commands it shows are printed below.
  </video>
</div>

Thirty-eight seconds: one Markdown file is run in the interpreter, built into a native
executable, and run again. Both runs print the same line, and the executable is 17,456 bytes.
Every string on screen comes from a real run of midad 0.7.0.

The clip has sound: a music bed, and no narration. It starts muted, because the page plays it
on load and a browser only allows that when the sound is off; the controls unmute it.

The file is a `fn` block that answers whether a number is prime, and an `exec` block that
counts with it:

````midad run primes.md
---
midad: "0.1"
module: primes
---

```fn
function is_prime(n: number): boolean {
  let d: number = 2;
  while (d * d <= n) {
    if (idiv(n, d) * d == n) {
      return false;
    }
    d = d + 1;
  }
  return n > 1;
}
```

```exec
let n: number = 200000;
let c: number = 0;
let i: number = 2;
while (i < n) {
  if (is_prime(i)) { c = c + 1; }
  i = i + 1;
}
print(str(c) + " primes below " + str(n));
```
````

The commands in the recording, and what each one printed:

```console
$ midad run primes.md
17984 primes below 200000

$ midad build primes.md --native-all -o primes
built primes (native executable via C, whole program)

$ ./primes
17984 primes below 200000

$ stat -c '%s bytes' primes
17456 bytes
```

`midad build --native-all` asks for a native executable, and the C backend can take this
whole program, so the binary runs without the interpreter and prints the same line. To
run something yourself, start with [Install](getting-started/install.md) or open the
[Playground](playground.md).
