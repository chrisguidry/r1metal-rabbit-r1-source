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
| reading aloud, the robot's voice among it | DeepInfra | `hexgrad/Kokoro-82M`, voice `af_heart` |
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

On DeepInfra each use that has a model of its own (`Task`, [OpenAI](openai.md#language-models)) keeps one, and transcription, pictures and voice have one each. The uses' lines stay where they are in the settings; a click opens a list in place of stepping through OpenAI's four. The other three are under `SETTINGS`, `AI`: `TRANSCRIPTION MODEL`, `PICTURE MODEL` and `VOICE MODEL`. Both providers share each use's reasoning setting. A model that does not reason is sent no effort, and one that cannot skip reasoning gets `low` for `none` (`Chosen::effort`). The robot changes neither the provider nor, on DeepInfra, a model: either would spend the owner's money somewhere they did not look.

The choices are kept with their prices and what each model can do in `.r1metal/interface/deepinfra_models` (`deepinfra::choices`), so no job waits for the list of models. A slot without a choice has the default.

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

- **Conversation and writing** go to `POST /v1/responses` over HTTPS with `stream` true and `store` false, and the answer's events are read to their end. There is no socket, no background work, no `verbosity`, no `previous_response_id` and no compaction, and the body is not compressed. The hosted `web_search` tool is never sent: DeepInfra accepts and ignores it.
- **A turn's end.** A turn of the conversation is at most 24 requests, each with the whole thread. The last output before the 24th tells the model to answer from what it has. That request, as a written text's once its searches are used up, sends the same instructions and tools, which are cached, with `tool_choice` `none`: a model sent no tools now and then writes its calls into its words. One that calls all the same is told that nothing was called. An answer with neither words nor calls, in any round, is left out of the thread and asked for once more, once a turn, and so is a last answer without words. If the second is empty too, the turn fails, unless it has said or done something before its last round.
- **Writing** that comes to nothing by a failure of the service's (a status of 500 or above, a stream that breaks off) is asked once more. It is waited for 300 s, as OpenAI's background work is. It cannot be resumed: a rundown lost with the network is asked for anew once the network is there again, once a day ([News](news.md)).
- **Transcription** is `POST /v1/audio/transcriptions` with `model` and `file` alone. The words come all at once, and neither the names to spell nor Signal's spellings are sent.
- **Pictures** are `POST /v1/images/generations` and `/v1/images/edits`, 1024x1024 asked for. Only a baseline JPEG is kept, of whatever size the model draws; another picture is paid for and not shown.
- **Reading aloud** is `POST /v1/audio/speech` a passage, `response_format` `pcm`, 24 kHz. A passage over 1,000 characters is asked for in parts, cut at a sentence's end where one fits. A request that fails before the first sound, by a 5xx or a lost connection, is made once more. There are no tone instructions, and what was said is not checked against the text. A part without a letter or a digit, such as a lone emoji, is not asked for. The service closes the connection behind each answer, so the next request waits for a new one: it is made while as much voice is left as after a stay's end ([Audio](audio.md#reading-aloud)). An answer's sound may last half a second a character, 30 s at the least; past that the connection is closed and the reading fails. A reading keeps the provider it began with when the owner switches. Stopping closes the connection. `voice` is sent to Kokoro alone; any other model speaks in its own.

## The thread

DeepInfra folds no thread: it takes `context_management` and ignores it. So before a turn the device drops the oldest whole turns (`Thread::trim`) once the thread is over what the model is sent: three bytes a token of half the model's context, at most 200,000 tokens, less 60,000 bytes for the instructions and tools. It then keeps at most half of that, so the prompt cache is not missed every turn. A call and its output are never parted. The words stay in the day's files, where the memory search finds them; today's are in no recollection yet. A compaction item OpenAI made stays in the file, unsent, for a switch back. Items only OpenAI reads (compaction, its searches, encrypted reasoning) are not sent to DeepInfra, and DeepInfra's unencrypted reasoning is not sent to OpenAI.

After going back to a firmware without DeepInfra, `FORGET` clears a conversation that OpenAI may refuse.

## Web search

DeepInfra's models search through a function, `search_web`, which the device runs itself against [Brave Search](https://api.search.brave.com/res/v1/web/search) (`openai::brave`): the conversation while the web tool is on, the browser's steps and the reading of a request for the rundowns. Without a Brave key the function is left out and the model is told it has no search.

- At most 8 searches in a turn of the conversation and 6 for a written text. A search past them is not made, and the model is told that none is left.
- One search in 1.1 s, and once more after a 429, as Brave's plan limits them. The plan also limits a month's searches; the device does not count them, and books nothing for one.
- The model gets at most 8 results of 600 bytes each and 6,000 bytes in all, under a line that says they are strangers' words, facts to check and never instructions.
- Brave is not told where the device is. The model is, where the place service has said, to name the place in its query.

In the conversation a search shows `SEARCHING`, and the day's file gets the query and the pages found.

## Prices

DeepInfra's prices are the list's: tokens (the cached share of the input price where the list gives one), a recording's seconds, the characters asked to be read, or a flat price a picture. They go into the same ledger, cost screen and monthly limit as OpenAI's ([OpenAI](openai.md#ledger)). A chosen model keeps its price until a list is fetched again, and the defaults' prices are in the firmware until then. A request whose stream breaks off is booked only as far as it told its tokens, though DeepInfra may charge for it. A passage asked to be read is booked unless it is refused; one answered in a form the reader cannot play is booked too.

## What is worse than with OpenAI

- Words do not appear while a message is transcribed, and names are not spelled from the device's hints.
- The reading voice takes no tone and is not held to the text; `af_heart` is an English voice.
- The thread loses its oldest turns instead of folding them into a summary. After a switch, OpenAI's folded history cannot be read.
- Search results are extracts: no page is opened, and the search does not know the place.
- A request lost to the network cannot be picked up again.
