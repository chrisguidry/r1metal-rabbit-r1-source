# transom

The R1 is a device of the owner's on their own transom server: it shows the exchanges people and agents send the owner there, questions and messages alike, sends the owner's answers, and tells a new one that is to be heard. The server is the owner's to run or to choose; the R1 speaks to that one alone. Screens: [Interface](interface.md#transom).

| Fact | Value |
|---|---|
| Pairing | a QR code the server's own pages show under `TRANSOM`, `DEVICES`, `PAIR A DEVICE`, scanned by the window that scans keys ([Pairing](#pairing)) |
| Server | public `https` servers only: a name every resolver knows, with a certificate of a public authority. One on the home network alone, by `http` or with a certificate of its own maker is not reached |
| Shown | what waits on the owner, what goes on, and the last 50 received or sent; their words, choices, links by title and files by number, no picture in a message; the pictures of who sent them ([Pictures](#pictures)) |
| Answered | with one of the choices, or in words typed or said; an ongoing exchange is ended from its page ([Answers](#answers)) |
| Not here | asking or telling something new, marking unread, groups, who else reads |
| The robot | has no way to it: no tool of the model's opens, reads or answers an exchange, and what is said to the robot never reaches the server |
| Files | `.r1metal/transom/`, never shown to a USB host or logged, and reached by the debug shell only for a host that gave the safe's passphrase ([Files](#files)) |
| Unpaired | nothing runs: no connection, no timer, no alarm, no file, no thread; as the partition is mounted the R1 looks once whether transom has files on it ([Threads](#threads)) |
| Code | `r1_funcore::domain::transom` (the protocol, the state the threads and the main loop share, every decision), `r1_funcore::ui::screen::transom` (the screens), `crates/impshell/src/transom/` (the threads, their connections and files) |

## Pairing

Opened while the R1 is not paired, `TRANSOM` shows the window that scans, which says where the server shows its code. The code reads `transom-pair:1?server=…&code=…&verifier=…` (`pairing::Pairing`): the server's address, a code good for one use and a short while, and the word that proves who asked for it. The R1 trades the two for a session (`POST /login/app`), asks the server the owner's name (`GET /`, answered by a redirect to their own page), and registers itself as `rabbit r1` in the owner's list of devices (`PUT /@NAME/devices/ID`), under an ID drawn anew at every pairing. Nothing is paired before all three are done; then the window tells the server's host and the owner's name. Where the server is not reached after the code was traded, the window tells why and asks again while the R1 goes on trying: a new code takes the place of the sign-in begun, which the server is asked once to end.

| Scanned or failed | Bar |
|---|---|
| a web address, as the page shows for a phone's browser | `USE PAIR A DEVICE` |
| another code | `NOT A PAIRING CODE` |
| a code of a later form | `R1 NEEDS AN UPDATE` |
| a server not under `https` | `NO HTTPS SERVER` |
| the code spent or too old, the server not reached | `REFUSED`, `NO NETWORK`, `NO ANSWER` and the other causes ([Interface](interface.md#notes-and-texts)); the window asks for a new code |

**Unpair.** `UNPAIR`, last in transom's settings, takes a second click. It takes the files away at once, then asks the server once to end the session (`POST /logout`). Where the server is not reached then, the session lives on at the server, though the R1 has forgotten it: `DEVICES` on the server's page lists the R1 and removes it, and so it does an R1 that is lost. A session the server has ended (401 with a challenge of transom's own; a proxy's 401 or page ends nothing) takes the files away the same way, and the window comes back with `SESSION ENDED`.

What the owner answered and the server had not taken goes with a sign-in. How many answers that were is kept until the next pairing, and the window tells it (`1 ANSWER LOST`).

## The feed and the lists

Awake, the `transom feed` thread follows the server's live feed (`GET /@NAME/exchanges` as `text/event-stream`) on a connection of its own. Once it stands, the R1 registers itself anew and reads three lists (`service::LISTS`: what may wait on the owner, what goes on, the last 50), so that nothing is missed between the two. Each event brings one exchange whole or tells that one is gone. A feed silent for 45 s, three of the server's keepalives, counts as lost (`feed::SILENCE`), and is opened again after 1, 2, 4, 8, 16, 32 and then every 60 s; the waits begin anew only after a feed that stood for a minute. The feed holds the network while it stands ([Network](../firmware/network.md#holding-the-network)), but holds off no sleep, and ends with one.

What the server sends is held to bounds: a list to 8 MiB, an exchange to 1 MiB, a text to 64 KiB and a line to 1 KiB of what is shown, 64 choices, links or addresses, and 300 exchanges. Letters that draw nothing, those that turn the direction of writing among them, count as none: a name or a label of nothing else falls back to the handle or the key.

## Pictures

The server tells an exchange's `from_picture` and `to_picture`, each the address of a picture's version. While the feed stands, the `transom faces` thread fetches those the inbox shows and lacks, the newest exchange's first, over one connection, and ends once all are there. It asks only the server the R1 is paired with: an address elsewhere is not fetched, and no redirect is followed. Files of up to 256 KiB and 1024 px a side are read, PNG, baseline JPEG and lossless WebP (`codec::webp`). What is kept of each is its figure in one ink, 1064 bytes for the three sides it is drawn at (`gfx/portrait.rs`): a picture on a clear ground is its outline, a detail within it in a clear tone of its own left out as a hole; one without a clear ground is parted into its light and its dark by Otsu's cut, and turned round where the lighter part is at its border.

Each version is fetched once. One that is none the R1 draws, such as a lossy WebP, is not fetched again until a firmware changes the form of the file (`pictures::FORM`), which it does as it comes to read other files; before a file is read, a note of it is written, and one over which the app ended twice is let be; one the server did not give waits for the next feed, and after two faults of the network in a row the rest do too. Until a picture is there, and where none is, the initials stand in its place. Nothing waits for one: a device asleep fetches none, the alarm's fetch among it. 64 are held; those no exchange shows go first, and where all show, no more are fetched.

## Answers

An answer is written to the disk before it is sent (`outbox`), so that a restart, a sleep or a lost network loses none, and is sent again unchanged until the server says what became of it. It carries the revision of the message the owner had on screen, never a later one: the server refuses an answer to words the owner has not read. An exchange answered or shown is marked read there. Read marks wait behind the answers, but go before the next one after an answer the server could not take.

| The server says | What the page tells |
|---|---|
| taken | the answer, `you answered` |
| someone answered first | who, and their answer; `your answer was not taken: Alex answered first` |
| the message changed | it is read anew first; `your answer was not taken: the message changed before it arrived`, the words standing as the draft again where the message still takes an answer |
| over, replaced, gone, refused | `your answer was not taken`, and why |
| nothing, a page of a proxy's, a fault of the server's | `not sent yet`: tried again later, behind what waits for the other exchanges, so that one that fails holds up none |

An answer that was not taken stands on its exchange's page, over a restart too, until the owner answers anew or lets go of it with `Let go of it`. Where the R1 holds the exchange no more, the inbox has a line for it, `1 LOST ANSWER`, which opens it.

**Held messages.** The server holds what someone not allowed yet sends the owner (`pending`) and asks the owner about them in a question of its own, from `@transom`. The held exchange stands in the inbox as `NOT ALLOWED YET` and takes no answer; its page tells `held until you allow @deployer, which @transom asks you`. Once the owner allows the sender it opens as any other, and after a refusal it reads `DECLINED`.

Where the disk takes no file, an answer is not sent, since a restart would lose it: the `transom` thread tries the file again and goes on fetching meanwhile, and the answer's page tells `NOT WRITTEN`.

**Said answers.** While the button is held on a page that takes an answer, the `transom ear` thread records; `transom words` has the AI service the owner chose write it down (OpenAI, or DeepInfra where that is chosen), and the words stand as a draft, which a click sends. A recording that cannot be written down is kept in memory, one at a time, and the page offers `Try again` once nothing is being written down, since each try is paid for. While one is kept, no other is recorded over it: another exchange's page offers to let go of it first. A restart loses it, and every draft with it. A second recording takes the place of the draft that is there. What it costs is booked with Signal's messages, whose job it is the same as ([Cost](interface.md#cost)). Only what is said goes to that service: no message, no choice and no name does.

## Power

Asleep there is no feed. transom's settings set how often its alarm fetches: every 5, 10, 15 or 60 minutes, or never (15 by default), counted from the last fetch or the beginning of the sleep ([Sleep and clock](../firmware/sleep.md#the-alarms-list)). The fetch comes first, then what the owner answered and had not been sent. The last request may begin 45 s after the alarm (`WINDOW_MS`), and joining the network, connecting and reading all end 30 s after an errand began, so the device is held up for 75 s at the most; a fetch that comes to nothing is given up until the next alarm. An answer still on its way as the device goes to sleep has the same time.

**What is heard.** An exchange plays the notice when the server says that it is to be heard (`alerted`), which its urgency decides there, awake as asleep, once for each revision that sounds, while the owner has not read it; one marked unread anew does not sound again. Nothing sounds for what was there before the pairing, for an answer refused, or for what the owner sent. Asleep the notice comes with the fetch that finds it, so up to the interval late; `SOUNDS` at 0 plays none.

## Files

| File in `.r1metal/transom/` | Holds |
|---|---|
| `session` | the server, the session's token, the R1's ID and the owner's name there |
| `outbox` | the answers, ends and read marks not at the server yet, and the answers that were not taken; after a sign-in, how it ended and how many answers went with it |
| `notices` | what has sounded, so that nothing sounds twice |
| `settings` | the interval in minutes |
| `pictures` | its form, then the pictures of who sent the exchanges, a line for each: its address and its figure, `-` for one that is not drawn, or how many times its file was begun to be read |

Every file is written whole through `put` ([Storage](../firmware/storage.md)). They come into being with the first pairing. `session`, `outbox`, `notices` and `pictures` go with the sign-in, the session first, and the free blocks are handed back to the medium after them. Where `session` or `outbox` cannot be read, the R1 does not take itself for unpaired: the window tells `SIGN-IN NOT READ`, nothing is written over it, and only a new pairing, which says that it drops what waits, begins anew. The others are begun anew.

## Threads

`transom` keeps the files, sends and fetches; `transom feed` follows the feed; `transom faces` is there only while a picture lacks; they share one board with the main loop. The first two begin where the partition holds a file of transom's, or else once a screen of transom's shows, `transom ear` and `transom words` once an exchange's page does, and go on until the R1 is switched off. The main loop takes a report from the board only when a thread says something new, builds the rows only of a changed inbox, and draws the faces only of one that shows. Answers of the server's are read before the board is locked. None of them takes part in the conversation's turn, its connections or its sound. `transom ear` and `transom words` are a voiced job as Signal's dictation is ([Architecture](../architecture.md)).

## Privacy

Whoever reads the R1's data partition can read and answer as the owner on their transom server until the session is ended there. `r1 backup` holds the sign-in as the partition does, in an age file under the safe's passphrase; an R1 a backup is restored to is the same device to the server, and an unpairing takes nothing out of a backup. The logs tell what a request came to by its kind and status, never the token, the server, a name, a path or a word of a message. That transom was opened, and when, is kept with the other uses ([Interface](interface.md#home-and-the-menus)).

## Proof

funcore's tests run the whole state against made-up answers of a server: pairing to paired, each answer the server may give to an answer, the restart between, the alarm's window, the feed's waits. The page's tests drive the screens over that state: nothing is chosen when a page opens, a click sends once what was read, a message that changes under a choice lets go of it, an end and an unpairing take two clicks, a draft or a second click that came too fast to be meant sends nothing, and typed words outlast whatever takes the page's place. impshell's run the threads against a server of the tests under TLS (`net::served`): the feed, an answer, the pictures, the sleep, the unpairing, a server silent or never done.
