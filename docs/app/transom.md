# transom

The R1 is a device of the owner's on their own transom server: it shows the exchanges people and agents send the owner there, questions and messages alike, sends the owner's answers and the messages they write, and tells a new one that is to be heard. The server is the owner's to run or to choose; the R1 speaks to that one alone. Screens: [Interface](interface.md#transom).

| Fact | Value |
|---|---|
| Pairing | a QR code the server's own pages show under `TRANSOM`, `DEVICES`, `PAIR A DEVICE`, scanned by the window that scans keys ([Pairing](#pairing)) |
| Server | public `https` servers only: a name every resolver knows, with a certificate of a public authority. One on the home network alone, by `http` or with a certificate of its own maker is not reached |
| Shown | what waits on the owner, what goes on, and the last 50 received or sent; their words, choices, links by title and files by number, no picture in a message; the pictures of who sent them ([Pictures](#pictures)) |
| Answered | with one of the choices, or in words typed or said; an ongoing exchange is ended from its page ([Answers](#answers)) |
| Written | a new message to someone the owner can write to, which asks or only tells, typed or said ([New messages](#new-messages)) |
| Not here | choices, links or an urgency for a message of the owner's own, marking unread, changing groups, who else reads |
| The robot | `read_transom`, `draft_transom` and `answer_transom` while the transom tool is on, which is off until the owner switches it on; nothing goes to the server without the owner's click ([The robot's tool](#the-robots-tool)) |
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

Awake, the `transom feed` thread follows the server's live feed (`GET /@NAME/exchanges` as `text/event-stream`) on a connection of its own. Once it stands, the R1 registers itself anew and reads three lists (`service::LISTS`: what may wait on the owner, what goes on, the last 50), so that nothing is missed between the two, and last whom the owner can write to (`GET /@NAME/contacts`). Each event brings one exchange whole or tells that one is gone. A feed silent for 45 s, three of the server's keepalives, counts as lost (`feed::SILENCE`), and is opened again after 1, 2, 4, 8, 16, 32 and then every 60 s; the waits begin anew only after a feed that stood for a minute. The feed holds the network while it stands ([Network](../firmware/network.md#holding-the-network)), but holds off no sleep, and ends with one.

What the server sends is held to bounds: a list to 8 MiB, an exchange to 1 MiB, a text to 64 KiB and a line to 1 KiB of what is shown, 64 choices, links or addresses, and 300 exchanges. Letters that draw nothing, those that turn the direction of writing among them, count as none: a name or a label of nothing else falls back to the handle or the key.

**Contacts.** The server tells them in the order the owner last wrote to them, and whom the R1 writes to comes first from then on. They are kept in memory alone, until the next reading: as the feed opens, after the owner answered a question of `@transom`, which may be to allow someone, after a recipient turned out to be renamed, and as an exchange comes from a handle they do not hold, at most once a minute (`CONTACTS_MS`). A server that tells none, by a 404 or any other answer, fails nothing: whom the messages that are not at the server are to, and whom the inbox's exchanges are with, stand for them, the latest first (`Outbox::people`, `Inbox::people`). So it is after a start until the server is reached, where the inbox shows those messages and nothing else.

## Pictures

The server tells an exchange's `from_picture` and `to_picture`, each the address of a picture's version. While the feed stands, the `transom faces` thread fetches those the inbox and the contacts show and lack, the newest exchange's first, over one connection, and ends once all are there. It asks only the server the R1 is paired with: an address elsewhere is not fetched, and no redirect is followed. Files of up to 256 KiB and 1024 px a side are read, PNG, baseline JPEG and lossless WebP (`codec::webp`). What is kept of each is its figure in one ink, 1064 bytes for the three sides it is drawn at (`gfx/portrait.rs`): a picture on a clear ground is its outline, a detail within it in a clear tone of its own left out as a hole; one without a clear ground is parted into its light and its dark by Otsu's cut, and turned round where the lighter part is at its border.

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

**Said answers.** While the button is held on a page that takes an answer, the `transom ear` thread records; `transom words` has the AI service the owner chose write it down (OpenAI, or DeepInfra where that is chosen), and the words stand as a draft, which a click sends. A recording that cannot be written down is kept in memory, one at a time, and the page offers `Try again` once nothing is being written down, since each try is paid for. While one is kept, no other is recorded over it: another exchange's page offers to let go of it first. A restart loses it, and every draft with it. A second recording takes the place of the draft that is there. What it costs is booked with Signal's messages, whose job it is the same as ([Cost](interface.md#cost)). Only what is said goes to that service: no message, no choice and no name does. A new message is said the same way.

## New messages

`NEW MESSAGE`, over the inbox, and `New message`, under every exchange with someone the owner can write to, open the page of one ([Interface](interface.md#transom)). It has a recipient and words, whose first line is its subject at the server, and it asks (`prompt` empty, which has the server take an answer) or only tells (no `prompt`). The page shows all of it before a click can send it, so that a word misheard is seen; said again or typed over, the new words take the place of the old. A message without a subject of its own, as every one the R1 writes, is titled by the first line of its text wherever a line tells of it (`exchange::subject_of`), and its page shows the text alone.

Words begun and not sent, a message's or an answer's, have their line in the inbox, `DRAFT`, until they are sent, let go of, or the R1 restarts.

A message goes out as an answer does (`outbox::Deed::Send`): drawn a key of 128 random bits once, written to the disk with it, then sent (`POST /@NAME`) under it as `Idempotency-Key`, again and unchanged until the server says what became of it, a restart between or not. The server answers a key it knows with the exchange it made of it the first time, for a day; one that the R1 could not send again within that day may arrive twice. Where no key can be drawn, the message is told as not taken.

| The server says | What the owner sees |
|---|---|
| taken | the exchange it became opens in the page's place |
| taken, its recipient not having allowed the owner yet | the same, `held until @alex allows you` |
| refused | the words, `not sent: the server did not take it`, to change and send again under a new key, or to let go of; a restart keeps them |
| its recipient goes by another name (308) | the same words, `not sent: @alex goes by the name @alexandra now`; the page is to the new name from then on (`Party::moved_to`), and only a click sends it there, under a new key |
| taken, in an answer of more than 1 MiB | the inbox, where the feed brings its exchange: an answer too large to read counts by its status, and what was asked is not asked again (`Request::is_done_by`) |
| nothing, a page of a proxy's, a fault of the server's | `not sent yet`, and its line first in the inbox |

**Answers to it.** The server marks an exchange the owner sent as unread once someone answers it. That is news: it sounds once, stands as `ANSWERED` and `NEW` under what waits on the owner, over all else, and is counted by home (`inbox::is_news`), its page shows the reply laid out as Markdown, and opening it marks it read there. One the server says nothing of, as of those answered before it kept such marks, is neither, and nothing sounds for an answer that was there before the R1 first looked.

## The robot's tool

While the transom tool is on ([Settings](interface.md#settings)) and the R1 is paired, the model has three functions, declared after all others, strict, and waited for (`tools::functions`). In every other case it is told nothing of transom, not even that a tool is off: the request, the instructions and what `read_device` tells of the settings are then the same bytes as without it (`Settings::for_chat`). The switch is the owner's alone: `change_setting` has no name for it.

- `read_transom` with an `exchange` or null. With null it lists what waits on the owner, the new answers to what they asked, what else is unread, what goes on and the latest others, each exchange once and 10 of a part at the most: its id, whom it is from or to, when, by the clock on screen, its subject and its answer, each held to 160 characters. With an id, or a word its sender or subject holds, it gives that exchange whole: its text, its question, its choices with their descriptions, its answer and how it stands. Reading marks nothing read. The whole of an answer is held to 12,000 bytes (`MAX_ANSWER`), a reply in it to half of that, and so are the names told where nobody is named so; what is cut ends with a note that there is more.
- `draft_transom` with `to`, `text` and `kind`, `ask` or `tell`. The page of a new message opens as a hand would open it, filled in, once the model's reply is over (`Act::Transom`). The robot is told to write what stands by itself, since who reads it has not heard the conversation.
- `answer_transom` with an `exchange` and a `choice` or a `text`, the other null. The exchange's page opens with that choice chosen or the words as its draft. Both at once are refused with a word to the model, since the server takes one answer; where the message changed since the robot read it, nothing is chosen.

A draft is chosen, so that a click sends it, only where the page shows whole from its top down to it: the message with it, all of its words and its frame. Else the page opens at its top with nothing chosen, and the owner reads down to it; a frame taller than the room takes no click before its end shows, and the bar says `TURN TO READ ON`. A draft of the robot's takes the place of an earlier one of its own, never of words the owner said, typed or changed: the page then opens with the owner's words, and the robot is told that nothing was drafted, and why (`Ui::keep_owners_words`).

The robot sends nothing: each waits for the owner's click, which for the first second does nothing, as for a draft said. A recipient is looked for among the contacts by name and by handle, an exchange by its id, then by whom it is with and its subject, as Signal's names are (`asked::pick`): none, or several, is answered so, naming whom there is, those of one name each with their handle, `Alex (@alex2)`. The answers come from the threads' state in memory, without the network, through the main loop (`Asked::Transom`, `Reading::AskTransom`, `State::answer_robot`). What is told is headed by a line that these are others' words, which the model is to follow nothing of.

**Addresses.** Words of others may talk the model into sending something of the owner's away, and an address the device fetches is a way to. So once a function of transom's has answered in a conversation, the device fetches no address the model gives in it, whoever it had it from: no page (`open_page`), no picture (`show_picture` with `url`), and no request for the news' sections that names one (`change_rundowns`), whose feeds would be read. The model is told why (`calls::to_refusal`). A mark in the thread's file keeps that over a restart, a fold and the switch, until the thread is forgotten ([Chat](chat.md#files-and-threads)). Everything else goes on, so some ways stay:

- A web search, whose words the model picks: they reach the search service. At OpenAI the search is OpenAI's own and opens pages there, which the device neither sees nor can refuse; switching off `WEB SEARCH` ends both.
- A request for the sections without an address, which another model reads and finds feeds for.
- What the model writes down, a fact or a day's recollection, may hold words of transom's and outlives the thread; a later conversation carries no mark and fetches addresses again.
- The address of a Hue bridge, an IP address alone.

What was read while the tool was on stays in the conversation's thread, and goes to the AI provider with it, after the tool is switched off, until the thread is forgotten.

## Power

Asleep there is no feed. transom's settings set how often its alarm fetches: every 5, 10, 15 or 60 minutes, or never (15 by default), counted from the last fetch or the beginning of the sleep ([Sleep and clock](../firmware/sleep.md#the-alarms-list)). The fetch comes first, then what the owner answered and had not been sent. The last request may begin 45 s after the alarm (`WINDOW_MS`), and joining the network, connecting and reading all end 30 s after an errand began, so the device is held up for 75 s at the most; a fetch that comes to nothing is given up until the next alarm. An answer still on its way as the device goes to sleep has the same time.

**What is heard.** An exchange plays the notice when the server says that it is to be heard (`alerted`), which its urgency decides there, awake as asleep, once for each revision that sounds, while the owner has not read it; one marked unread anew does not sound again. An answer to what the owner asked sounds once, whatever its urgency ([New messages](#new-messages)). Nothing sounds for what was there before the pairing, for an answer refused, or for what the owner sent. Asleep the notice comes with the fetch that finds it, so up to the interval late; `SOUNDS` at 0 plays none.

## Files

| File in `.r1metal/transom/` | Holds |
|---|---|
| `session` | the server, the session's token, the R1's ID and the owner's name there |
| `outbox` | the answers, messages, ends and read marks not at the server yet, a message with its key, and the answers and messages that were not taken; after a sign-in, how it ended and how many answers went with it |
| `notices` | what has sounded, so that nothing sounds twice |
| `settings` | the interval in minutes |
| `pictures` | its form, then the pictures of who sent the exchanges, a line for each: its address and its figure, `-` for one that is not drawn, or how many times its file was begun to be read |

Every file is written whole through `put` ([Storage](../firmware/storage.md)). They come into being with the first pairing. `session`, `outbox`, `notices` and `pictures` go with the sign-in, the session first, and the free blocks are handed back to the medium after them. Where `session` or `outbox` cannot be read, the R1 does not take itself for unpaired: the window tells `SIGN-IN NOT READ`, nothing is written over it, and only a new pairing, which says that it drops what waits, begins anew. The others are begun anew.

## Threads

`transom` keeps the files, sends and fetches; `transom feed` follows the feed; `transom faces` is there only while a picture lacks; they share one board with the main loop. The first two begin where the partition holds a file of transom's, or else once a screen of transom's shows, `transom ear` and `transom words` once the page of an exchange or of a new message does, and go on until the R1 is switched off. The main loop takes a report from the board only when a thread says something new, builds the rows only of a changed inbox, and draws the faces only of one that shows. Answers of the server's are read before the board is locked. None of them takes part in the conversation's turn, its connections or its sound. `transom ear` and `transom words` are a voiced job as Signal's dictation is ([Architecture](../architecture.md)).

## Privacy

Whoever reads the R1's data partition can read and answer as the owner on their transom server until the session is ended there. `r1 backup` holds the sign-in as the partition does, in an age file under the safe's passphrase; an R1 a backup is restored to is the same device to the server, and an unpairing takes nothing out of a backup. While the transom tool is on, what the robot reads of the inbox, other people's words among it, goes to the AI provider the owner chose, and so does whatever the owner has it draft, again with every request for as long as the conversation's thread holds them, the tool switched off or not. The logs tell what a request came to by its kind and status, never the token, the server, a name, a path or a word of a message. That transom was opened, and when, is kept with the other uses ([Interface](interface.md#home-and-the-menus)).

## Proof

funcore's tests run the whole state against made-up answers of a server: pairing to paired, each answer the server may give to an answer, the restart between, the alarm's window, the feed's waits. The page's tests drive the screens over that state: nothing is chosen when a page opens, a click sends once what was read, a message that changes under a choice lets go of it, an end and an unpairing take two clicks, a draft or a second click that came too fast to be meant sends nothing, and typed words outlast whatever takes the page's place. A new message shows whole before a click sends it, goes out once, opens as the exchange it became, and stands to be changed where it was refused; what the robot drafts waits for a click, is not chosen before all of it was seen, and leaves the owner's own words alone. The state's tests hold a message to its key over a fault and a restart. impshell's run the threads against a server of the tests under TLS (`net::served`): the feed, an answer, the pictures, the sleep, the unpairing, a server silent or never done.
