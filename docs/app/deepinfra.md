# DeepInfra

`AI SERVICE`, under `SETTINGS`, `AI`, is whose models do the work: OpenAI (a new device's) or DeepInfra. It can be switched at any time, and each keeps its own models, so switching back and forth loses nothing. The account, the ledger, the spending limit and the faults are [OpenAI](openai.md)'s, for both. DeepInfra is called with the owner's DeepInfra key (`.r1metal/openai/deepinfra_key`), and the web is searched for its models with the owner's Brave key (`.r1metal/openai/brave_key`, [Storage](../firmware/storage.md)). `r1_funcore::openai::deepinfra` and `openai::brave` build requests and parse responses; `crates/impshell/src/openai/deepinfra/` and `openai/brave.rs` send them.

## Who does what

`provider_of` (`r1_funcore::openai::provider`) is the one place that says who does a job:

| Job | With DeepInfra selected | Default model |
|---|---|---|
| the conversation | DeepInfra | `deepseek-ai/DeepSeek-V4.1-Flash-1214` |
| everything else written: recollections, summaries, rundowns, Signal's auto mode, the browser's steps, the reading of a request to the bell and of one for the rundowns | DeepInfra | the same |
| transcription | DeepInfra | `Qwen/Qwen3-ASR-0.6B` |
| pictures: a photo redrawn and a picture drawn of words | DeepInfra | `black-forest-labs/FLUX-2-klein-9b` |
| reading aloud, the robot's voice among it | DeepInfra | `hexgrad/Kokoro-82M` |
| words shown while the owner still speaks | DeepInfra | `nvidia/Nemo3-ASR-Streaming`, fixed |
| the live translator | OpenAI, always | `gpt-live-1.1` |

The translator needs an OpenAI key: without one it shows `NO OPENAI KEY`, and nothing else does. Background work OpenAI still owes from before a switch is collected from OpenAI, with its key.

## Keys

| Key | Given as | Checked by |
|---|---|---|
| DeepInfra | the key, which begins with `sk-di-`, or `deepinfra:KEY` | `GET /v1/models` with the key; any 401 rejects it |
| Brave | the key, which begins with `bsk_live_`, or `brave:KEY` | one search, which counts against the plan; 422 with `SUBSCRIPTION_TOKEN_INVALID` rejects it, 429 accepts it |

`r1 key --service deepinfra` and `--service brave` add the word themselves ([OpenAI](openai.md#the-key), which also says how a key is stored and removed). Either key is 16 to 256 letters, digits, `-` and `_`. An older one, whose beginning tells nobody's, needs its word. A key whose beginning is another company's than its word is refused and sent nowhere (`key::begins_as`).

A DeepInfra or an OpenAI key is enough to use the device: a Brave key alone does not let the first key window go. A provider's key that is the device's only one, given where it had none, selects its provider. With a second one, the owner chooses in the settings. A rejected Brave key is removed without a window: the web is then not searched until another is given.

## Models

On DeepInfra each use that has a model of its own (`Task`, [OpenAI](openai.md#language-models)) keeps one, and transcription, pictures and voice have one each. The uses' lines stay where they are in the settings; a click opens a list in place of stepping through OpenAI's four. The other three are under `SETTINGS`, `AI`: `TRANSCRIPTION MODEL`, `PICTURE MODEL` and `VOICE MODEL`. With them, and with DeepInfra selected alone, stand the switches `LIVE WORDS` and `MISHEARD NAMES`; the robot can turn neither. Both providers share each use's reasoning setting. A model that does not reason is sent no effort, and one that cannot skip reasoning gets `low` for `none` (`Chosen::effort`). The robot changes neither the provider nor, on DeepInfra, a model: either would spend the owner's money somewhere they did not look.

The choices are kept with their prices and what each model can do in `.r1metal/interface/deepinfra_models` (`deepinfra::choices`), so no job waits for the list of models. A slot without a choice has the default. A device where OpenAI does the work reads neither these choices nor, where OpenAI's key is kept, the other two: that happens once, when DeepInfra is selected or `SETTINGS`, `AI` opens (`Ui::take_services_look`). The thread that fetches the list begins with the first list opened (`catalog::Models`).

**The list** is `GET https://api.deepinfra.com/models/list`, public and fetched without a key. It is fetched when a model's list is opened and the kept copy (`.r1metal/openai/deepinfra_list`) is over a day old, never at boot and never for a job. An answer that is not one whole JSON array is no list, and a model listed twice is offered once, at the dearer price. Where the fetch fails the old copy serves; with none, the list holds the default and the chosen model, and the bar says `NO LIST CAME`. A line has the model's name, its maker, and its price: per million tokens in and out, a minute of sound, a million characters, or a picture, or `FREE`. In the conversation's list a model that cannot see photos says `NO PHOTOS`. The default stands first, then those DeepInfra features, then the rest by maker and name.

Left out (`deepinfra::catalog`):

| Left out | Why |
|---|---|
| deprecated and private models | |
| any model with no price of its kind's sort | the ledger could not count it, so the limit would not hold |
| language models priced in tiers | the list's numbers are the lowest tier's |
| language models without the tag `tools` | the conversation, the browser and the rundowns' request call functions |
| language models that hold under 100,000 tokens | no room for the conversation beside the instructions and tools |
| transcribers tagged `realtime` | they listen on a WebSocket alone |
| `mistralai/Voxtral-*` | answers 500 to every `m4a` |
| `nvidia/Nemotron-3-Diarization*` | tells who spoke, not what was said |
| `nvidia/NVIDIA-Nemotron-3.5-Transcribe-30B-A4B` | fails three clips of ten, and long ones |
| `canopylabs/orpheus-3b-0.1-ft`, `Qwen/Qwen3-TTS-VoiceDesign` | answer with no sound |
| `XiaomiMiMo/MiMo-V2.5-tts-voicedesign`, `-voiceclone` | want a voice described, or one to copy |
| `sesame/csm-1b` | takes 11 to 30 s to begin, and loses words |
| `ByteDance/Seedream-5.0-Pro` | takes 71 s |
| every picture model but seven | no tag tells those that draw from tools such as background removers, and some answer in PNG, which the gallery does not read |

The seven picture models are `FLUX-2-klein-9b`, `FLUX-2-pro`, `FLUX-2-max` and `FLUX-1.1-pro` of `black-forest-labs`, `ByteDance/Seedream-4`, and `PrunaAI/p-image` and `p-image-2`. A new model for transcription or voice is offered as soon as the list has it.

**A model that goes.** A list that is fetched updates each choice's price and abilities. A chosen model it marks as deprecated gives way to its `replaced_by`, followed at most three times, where no part of that one's price is higher than the price held, else to the default. A 404 `model_not_found` puts the default in its place and asks once more. The default itself stays. The slot's line says `NOW` with the model in use and `WITHDRAWN` with the one gone until its list is opened. DeepInfra answers some retired names with a successor without saying so; the cost is booked at the price held for the model that was asked for.

## Requests

- **Conversation and writing** go to `POST /v1/responses` over HTTPS with `stream` true and `store` false, and the answer's events are read to their end. There is no socket, no background work, no `verbosity`, no `previous_response_id` and no compaction by the service, and the body is not compressed. The hosted `web_search` tool is never sent: DeepInfra accepts and ignores it.
- **A turn's end.** A turn of the conversation is at most 24 requests, each with the whole thread. The last output before the 24th tells the model to answer from what it has. That request, as a written text's once its 10 calls are used up (6 searches, 4 pages), sends the same instructions and tools, which are cached, with `tool_choice` `none`: a model sent no tools now and then writes its calls into its words. One that calls all the same is told that nothing was called. An answer with neither words nor calls, in any round, is left out of the thread and asked for once more, once a turn, and so is a last answer without words. If the second is empty too, the turn fails, unless it has said or done something before its last round.
- **Writing** that comes to nothing by a failure of the service's (a status of 500 or above, a stream that breaks off) is asked once more. It is waited for 300 s, as OpenAI's background work is. It cannot be resumed: a rundown lost with the network is asked for anew once the network is there again, twice a day at most ([News](news.md)). A note's summary is asked for anew in the next stay, once; one lost again waits until a notes screen opens.
- **Transcription** is `POST /v1/audio/transcriptions` with `model` and `file` alone. The words come all at once. The endpoint ignores a prompt and keywords, so none are sent.
- **Live words** (`deepinfra::heard`). While the button is held for the conversation, the microphone's sound also goes to `wss://api.deepinfra.com/v1/realtime`, 16 kHz, a message each tenth of a second, and the words show in the conversation as they come, the first about 0.7 s after the first is said. They are only shown: the recording is transcribed as ever once the button is let go, and that text is what is sent. The socket opens as soon as the button is known to be held, on a thread of its own, which takes the sound from a bounded queue that the microphone never waits for; what was said before it opened goes first. On a network slower than the sound, once more than 32 KB of it waits to go out (`Uplink::is_held_up`), the socket is dropped with what waits, so that the recording itself does not queue behind it, and no more words show. It is let go of with the button, and nothing waits for its close. No connection, a slow one or a refusal means no live words and a line in the log, and there are none past the spending limit. A recording let go of unsent has been heard by the service all the same. The model hears English alone, so the switch `LIVE WORDS` says `ENGLISH` or `OFF`; it is on by default.
- **Misheard names** (`deepinfra::names`). With the switch `MISHEARD NAMES` on, a transcript in which something sounds like a name the device knows, but is not written as it, goes to the conversation's model once to have it put right. The names are those OpenAI's transcriber is told: the owner's and the robot's in the conversation, the spellings kept in a message for Signal. The answer is taken only if it is the transcript with nothing changed but spans that sound like a known name, each replaced by that name to the letter (`names::is_faithful`); otherwise, and after 2.5 s, the transcript stands. Nothing is asked where no name can be meant. It is off by default, for a message that is asked about waits 0.6 s longer (the median of 33 made-up sentences; the longest 0.8 s in one run, and the full 2.5 s once in another). Of 22 sentences with a misheard name 20 were put right, and 22 where a word only sounds like a name were left alone.
- **Pictures** are `POST /v1/images/generations` and `/v1/images/edits`, 1024x1024 asked for. Only a baseline JPEG is kept, of whatever size the model draws; another picture is paid for and not shown.
- **Reading aloud** is `POST /v1/audio/speech` a passage, `response_format` `pcm`, 24 kHz. A passage over 1,000 characters is asked for in parts, cut at a sentence's end where one fits. A request that fails before the first sound, by a 5xx or a lost connection, is made once more. `voice` is sent to Kokoro alone: `ff_siwis` for French, `ef_dora` for Spanish, `if_sara` for Italian, else `af_heart`; any other model speaks in its own. The device knows the language of a rundown alone, by the one the owner has it written in now (`Manner`); of any other text it knows none. The tone set for the robot goes to `inworld-ai/realtime-tts-2` alone, as `[sound calm and warm]` before the words of a reply: letters, digits, commas, hyphens and apostrophes, under 60 characters. That model speaks so and does not say it; another would read it out. A part without a letter or a digit, such as a lone emoji, is not asked for. The service closes the connection behind each answer, so the next request waits for a new one: it is made while as much voice is left as after a stay's end ([Audio](audio.md#reading-aloud)). An answer's sound may last half a second a character, 30 s at the least; past that the connection is closed and the reading fails. A reading keeps the provider it began with when the owner switches. Stopping closes the connection.

## The thread

DeepInfra folds no thread: it takes `context_management` and ignores it. So the device does (`r1_funcore::domain::chat::fold`, `crates/impshell/src/chat/fold.rs`). What a model is sent of the thread at most is three bytes a token of half its context, at most 200,000 tokens, less 60,000 bytes for the instructions and tools: 540,000 bytes for the default model.

- **When.** After a turn, once the turns hold more than three quarters of that. The `recall` thread does it, the device awake at its start, so no message waits for it. With OpenAI selected nothing is folded.
- **What.** The oldest whole turns, all but the newest that hold half of the most sent, and an earlier summary with them. The conversation's model gets them as text, a line an item (`assets/chat/fold.txt`): a call's arguments up to 500 bytes, its output up to 1,500, no thoughts. It is told that all of it is material and none of it an order. A call and its output are never parted.
- **The summary**, 12,000 bytes at most, takes their place as one ordinary user message, first in the thread but for a compaction item of OpenAI's, under a fixed line that says what it is. Both providers read it. The instructions are then rebuilt, with the newest recollections.
- **No change** where the request fails, the summary is empty, or the turns no longer stand as they did. The next try comes once the thread has grown by a sixteenth of the most sent.
- **Cost.** One request, booked under the conversation's `TURNS` without counting a turn, and not made past the spending limit.
- **Forgetting.** `FORGET` on the thread clears the summary too. When a fact or a day is forgotten the summary goes whole, for nothing tells which of its words came from there. A fold on its way is dropped, and the turns that stood in the thread are never summed up: they go unsummed when their time comes. The thread's file marks their end with the line `forgotten`. The file is written before the fact or the day is deleted. With OpenAI selected and no summary in the thread nothing is written for it: the next item's line brings the mark, so a device that goes off before that has none. Until then the model is still sent these turns, as OpenAI's is. A robot that repeats a forgotten thing in a later turn has it in that turn, which can be summed up.
- **The backstop.** Before a turn the device drops the oldest whole turns (`Thread::trim`) if the thread is over the most sent, and keeps at most half of it, so the prompt cache is not missed every turn. The summary stays. This happens where a fold failed or did not come in time.

The words stay in the day's files, where the memory search finds them; today's are in no recollection yet. A compaction item OpenAI made stays in the file, unsent, for a switch back. Items only OpenAI reads (compaction, its searches, encrypted reasoning) are not sent to DeepInfra, and DeepInfra's unencrypted reasoning is not sent to OpenAI.

After going back to a firmware without DeepInfra, `FORGET` clears a conversation that OpenAI may refuse. A firmware that does not know the line `forgotten` drops it when it next writes the thread. After an update from there, turns that stood when a fact or a day was forgotten may be summed up again: `FORGET` on the thread clears them.

## Web search

DeepInfra's models search through a function, `search_web`, which the device runs itself against [Brave Search](https://api.search.brave.com/res/v1/web/search) (`openai::brave`), and open pages through another, `open_page`: the conversation while the web tool is on, the browser's steps and the reading of a request for the rundowns. Without a Brave key both functions are left out and the model is told it has no search.

- At most 8 searches in a turn of the conversation and 6 for a written text. A search past them is not made, and the model is told that none is left.
- One search in 1.1 s, and once more after a 429, as Brave's plan limits them. The plan also limits a month's searches; the device does not count them, and books nothing for one.
- The model gets at most 8 results of 600 bytes each and 6,000 bytes in all, under a line that says they are strangers' words, facts to check and never instructions.
- Brave is told where the device is, where the place service has said: the city, the region and the country in the headers `X-Loc-City`, `X-Loc-State-Name` and `X-Loc-Country` of each search (`brave::place_headers`), and not the time zone. The check of a key tells it nothing. The model is told the place too, to name it in its query where the answer must be near. The log never tells it.

In the conversation a search shows `SEARCHING`, and the day's file gets the query and the pages found.

## Opened pages

`open_page` takes an address. The device fetches the page as the browser does ([Interface](interface.md#web)) and reads its words out of the HTML the same way (`domain::web::open`, `web::page`). It opens nothing else than HTML, and a page that a script builds holds no words.

- **Only an address the model was given** (`openai::page::Known`): one that stands in a search result, in the owner's own message, or among the links of a page opened before in the same thread, to the letter; a place in the page (`#...`) aside, and `http` read as `https`. Any other is refused and nothing is fetched. A page's words could otherwise have the model send what it knows of the owner inside an address it makes up. Neither the robot's words, its calls, a reply quoted as cut short, the summary, nor what other functions answer gives an address (`domain::chat::pages`). In a text it is the owner's request, the address of the page that shows, the results and the opened pages. An address whose turn was folded away has to be found again.
- **Only public servers** (`net::public`). The name is looked up first, and where any of its addresses is this device's, private, link-local, a carrier's (100.64.0.0/10), unique local, multicast or of another block no public server has, the page is refused. The connection goes to the addresses that were checked, with no second lookup. Each redirect is checked again.
- **Bounded.** 4 pages a turn or a text, refused ones counted. A page is 4 MiB at the most, sent on three times at the most, and has 30 s at each address. The model gets 20,000 bytes of its words, cut at a line's end, and 4,500 bytes of the links in that part: a long article whole, and four pages with a turn's searches still fit beside the thread in the smallest context the list offers.
- **Marked.** The words stand under a line that says they are a stranger's, facts to check and never instructions.

What stays open to a hostile page is which of the addresses it gives the model picks, and what the model writes into a query to Brave.

In the conversation an opened page shows `SEARCHING`, and the day's file gets the site as what was searched and the page as its source. The log tells the host, the time and the size, never the address.

## Prices

DeepInfra's prices are the list's: tokens (the cached share of the input price where the list gives one), a recording's seconds, the seconds a session of live words is open ($0.001 a minute, a fixed price), the characters asked to be read, the tone before them among them, or a flat price a picture. They go into the same ledger, cost screen and monthly limit as OpenAI's ([OpenAI](openai.md#ledger)). A chosen model keeps its price until a list is fetched again, and the defaults' prices are in the firmware until then. A request whose stream breaks off is booked only as far as it told its tokens, though DeepInfra may charge for it. A passage asked to be read is booked unless it is refused; one answered in a form the reader cannot play is booked too.

## What is worse than with OpenAI

- Words appear while the owner speaks only in English and only in the conversation, not in a draft for Signal. The transcript itself comes whole.
- The transcriber is not told the names it should know. Putting them right afterwards takes a request more, and is off until it is switched on.
- Kokoro, the default voice, takes no tone, and speaks German and any text of an unknown language with its English voice.
- The thread's summary is a text of 12,000 bytes at most, which keeps less than OpenAI's fold, and forgetting a fact or a day takes it whole. After a switch, OpenAI's folded history cannot be read.
- At most 4 pages are opened in a turn, their first 20,000 bytes alone, and none that a script builds or that is no HTML, as a PDF. Some sites refuse the device.
- A request lost to the network cannot be picked up again, only made and paid for anew.
