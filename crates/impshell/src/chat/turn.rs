use super::{Robot, files, hue, read};
use crate::openai::chat::Conversation;
use crate::voiced::{ChoreRunner, ReadyCheck, Shared, Worker};
use crate::wifi::radio::{Hold, NetworkDown};
use crate::{clock, log, sys, timekeeper};
use r1_funcore::base::time::Moment;
use r1_funcore::domain::asked::Reply as Answered;
use r1_funcore::domain::chat::calls::{self, Effect, Step};
use r1_funcore::domain::chat::instructions::{self, Instructions};
use r1_funcore::domain::chat::reply::{self, Reply, Update};
use r1_funcore::domain::chat::state::{Input, Store, Turns, to_kind};
use r1_funcore::domain::chat::thread::{RobotState, Shown, TRIMMED_LINE, Thread};
use r1_funcore::domain::chat::tools::{self, Asked, Found, MemoryCall, Search, UNKNOWN};
use r1_funcore::domain::chat::transcript::{Entry, EntryKind};
use r1_funcore::domain::chat::{InputKind, MET_LINE, message, recall};
use r1_funcore::domain::settings::{Settings, Tools};
use r1_funcore::domain::voice::{Query, ShowWords};
use r1_funcore::openai::chat::answer::{Answer, Call};
use r1_funcore::openai::chat::request::{Location, user_message};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::provider::{Job, Provider, provider_of};
use r1_funcore::openai::transcript::Subject;
use std::ffi::CStr;

impl Worker for Robot {
    type State = Turns;
    type Stay = (Conversation, Hold);
    const NAME: &str = "chat";
    const THREADS: [&str; 2] = ["chat", "turns"];
    const FILE: &CStr = c"chat";
    const READY_CHECK: Option<ReadyCheck<Robot>> = Some(Robot::check_ready);
    const CHORE: Option<ChoreRunner<Robot>> = Some(Robot::run_chore);
    const LIVE_WORDS: Option<(Subject, ShowWords<Turns>)> = Some((Subject::Conversation, |turns, words| {
        let now = Moment::from_seconds(clock::local());
        turns.show_current(words.map(|words| Entry::new(EntryKind::User(InputKind::Voice), &now, words)));
    }));
    const DOWN: fn(&(Conversation, Hold)) -> &NetworkDown = |(_, hold)| hold.down();

    fn stay(&self, shared: &Shared<Robot>, _: bool) -> Result<(Conversation, Hold), Fault> {
        let hold = shared.account.hold()?;
        let mut conversation = Conversation::new(&shared.account, hold.down());
        if shared.board.lock().should_connect_ahead() {
            conversation.prepare();
        }
        Ok((conversation, hold))
    }

    fn turn(&self, shared: &Shared<Robot>, stay: &mut Option<(Conversation, Hold)>, inputs: Vec<Input>) {
        let Some((conversation, hold)) = stay else { return };
        let (mut instructions, provider) = shared.board.wait(|state| {
            let provider = provider_of(state.job.settings.terms.provider, Job::Chat);
            state.job.instructions.take().map(|instructions| (instructions, provider))
        });
        conversation.provider = provider;
        shared.run_turn(&mut instructions, inputs, (conversation, hold.down()));
        let mut state = shared.board.lock();
        state.job.give_instructions(instructions);
        state.job.note_turn();
        drop(state);
        shared.board.notify();
    }
}

impl Shared<Robot> {
    fn read_context(&self, instructions: &mut Option<Instructions>, told: (Tools, &Search)) -> (String, Thread) {
        (self.instructions(instructions, told), self.read_store(|store| store.thread.clone()))
    }

    fn settings(&self) -> Settings {
        self.board.lock().job.settings
    }

    pub(super) fn write_entry(&self, kind: EntryKind, text: &str) {
        self.write_entry_at(clock::local(), kind, text);
    }

    // Writes an entry into the day of the local time `local`, at its time of day.
    pub(super) fn write_entry_at(&self, local: u64, kind: EntryKind, text: &str) {
        let now = Moment::from_seconds(local);
        let entry = Entry::new(kind, &now, text);
        let robot = self.read_store(|store| store.memory.robot_name().map(String::from));
        match files::write_entry(&self.job.data, &now, &entry, robot.as_deref()) {
            Ok(day) => {
                let entries = files::entries(&self.job.data, &day);
                self.show_day(day, entries);
            }
            Err(e) => log!("chat: an entry is not kept: {e}"),
        }
    }

    fn add_item(&self, item: String) -> bool {
        self.change_store(|store| {
            let change = store.thread.add(item);
            files::write_item(&self.job.data, &change);
            change.is_folded()
        })
    }

    // Lets the thread's oldest turns go where the provider, which folds none, would be sent too much; the instructions then hold the newest recollections in their place. Before a turn's own items alone: a message with a photo is known by its place.
    fn trim_thread(&self, instructions: &mut Option<Instructions>, provider: Provider) {
        if provider == Provider::OpenAi {
            return;
        }
        let Some(most) = self.account.thread_bytes() else { return };
        let change = self.change_store(|store| {
            let change = store.thread.trim(most);
            change.iter().for_each(|change| {
                files::write_item(&self.job.data, change);
            });
            change
        });
        if change.is_some() {
            log!("{TRIMMED_LINE}");
            instructions::mark_stale(instructions);
        }
    }

    fn add_output(&self, call: &str, output: &str) {
        self.change_store(|store| {
            if let Some(change) = store.thread.add_output(call, output) {
                files::write_item(&self.job.data, &change);
            }
        });
    }

    fn add_shown(&self, kept: String, sent: String) -> Shown {
        self.change_store(|store| {
            let (change, shown) = store.thread.add_shown(kept, sent);
            files::write_item(&self.job.data, &change);
            shown
        })
    }

    // A message's words: those typed, or those said as the speech model writes them down, shown as they come; none where they could not be written down.
    fn write_message(&self, query: Query, down: &NetworkDown) -> Option<String> {
        let prompt = self.read_store(|store| instructions::to_speech_prompt(&store.memory));
        let time = Moment::from_seconds(clock::local()).to_time_text();
        let mut words = String::new();
        let mut on_words = |text: &str| {
            words.push_str(text);
            self.set_current(Some(Entry {
                kind: EntryKind::User(InputKind::Voice),
                time: time.clone(),
                text: words.clone(),
            }));
        };
        let subject = (Subject::Conversation, prompt.as_str());
        self.write_down(query, down, subject, "chat: what was said is not written down", Some(&mut on_words))
            .inspect_err(|fault| {
                self.fail(fault);
                self.set_current(None);
            })
            .ok()
    }

    fn run_turn(
        &self,
        instructions: &mut Option<Instructions>,
        inputs: Vec<Input>,
        (conversation, down): (&mut Conversation, &NetworkDown),
    ) {
        let place = timekeeper::read_location(&self.job.data);
        let city = place.as_ref().map(|place| place.city.as_str());
        // Each item as the thread keeps it, and one that goes with a photo as the turn's requests send it.
        let mut items = Vec::new();
        for input in inputs {
            let (kind, words, cut_reply, photo) = match input {
                Input::Wake => {
                    self.board.tell(|state| state.begin_wake());
                    let wake = message::to_wake_message(&message::to_stamp(clock::local(), city, None));
                    items.push((user_message(&wake, &[]), None));
                    continue;
                }
                Input::Message { query, cut_reply, photo } => {
                    (to_kind(&query), self.write_message(query, down), cut_reply, photo)
                }
            };
            // Its own statement: a photo a message of no words gives back drops outside the board's lock.
            let said = self.board.lock().job.take_words(kind, words, cut_reply, photo);
            if let Ok(said) = said {
                let (entries, item) = message::compose(said, clock::local(), city);
                for (kind, text) in entries {
                    self.write_entry(kind, &text);
                }
                items.push(item);
            }
            self.set_current(None);
        }
        if items.is_empty() {
            self.set_idle();
            return;
        }
        self.trim_thread(instructions, conversation.provider);
        let mut shown = Vec::new();
        for (item, sent) in items {
            match sent {
                Some(sent) => shown.push(self.add_shown(item, sent)),
                None => {
                    self.add_item(item);
                }
            }
        }
        self.answer(instructions, (conversation, down), (place.as_ref(), &shown));
    }

    fn instructions(&self, instructions: &mut Option<Instructions>, told: (Tools, &Search)) -> String {
        if let Some(text) = instructions::warm_text(instructions, sys::monotonic(), told) {
            return text.into();
        }
        let (memory, plan) =
            self.read_store(|store| (store.memory.clone(), store.robot.as_ref().and_then(RobotState::plan)));
        let today = Moment::from_seconds(clock::local()).to_compact_date();
        let days = files::read_recall_days(&self.job.data, &today);
        let text = instructions::to_instructions(&memory, plan.as_ref(), &days, told);
        let told = (told.0, told.1.clone());
        instructions.insert(Instructions::new(text, told, sys::monotonic())).text.clone()
    }

    fn begin_voice(&self) -> bool {
        if self.read_store(Store::is_muted) {
            return false;
        }
        let task = self.read_store(|store| instructions::to_voice_instructions(&store.memory));
        self.board.lock().job.begin_voice(task);
        self.board.raise();
        true
    }

    fn add_passages(&self, passages: Vec<String>) {
        for passage in passages {
            self.board.lock().job.add_passage(passage);
            self.board.raise();
        }
    }

    fn write_answer(&self, answer: &Answer) {
        for (kind, text) in reply::to_entries(answer) {
            self.write_entry(kind, &text);
        }
        self.set_current(None);
        if let Some(line) = reply::to_cut_line(answer) {
            log!("{line}");
        }
    }

    fn answer(
        &self,
        instructions: &mut Option<Instructions>,
        (conversation, down): (&mut Conversation, &NetworkDown),
        (place, shown): (Option<&Location>, &[Shown]),
    ) {
        self.board.lock().job.begin_answer();
        let has_voice = self.begin_voice();
        let mut reply = Reply::new(has_voice);
        let ending = loop {
            // The tools of each round are those on as it begins, so a switch counts from the next request.
            let settings = self.settings();
            let search = Search::new(&settings, place, || self.account.has_search_key());
            let tools = tools::request_tools(settings.tools, &search, place);
            let (text, thread) = self.read_context(instructions, (settings.tools, &search));
            self.set_thinking();
            reply.begin_round(Moment::from_seconds(clock::local()).to_time_text(), conversation.provider);
            let mut items = thread.to_sent(shown);
            if conversation.provider == Provider::OpenAi {
                items = thread.to_openai(items);
            }
            let round = reply.round();
            let result = conversation.turn((&text, &items, &tools), round, |event| {
                let update = reply.take_event(event);
                if let Some(phase) = update.phase() {
                    self.set_phase(phase);
                }
                if let Update::Text(entry) = update {
                    self.set_current(Some(entry));
                    self.add_passages(reply.take_passages(false));
                }
            });
            let now = sys::monotonic();
            instructions.iter_mut().for_each(|instructions| instructions.mark_used(now));
            let answer = match result {
                Ok(answer) => answer,
                Err(fault) => break Err(fault),
            };
            let tool_calls = answer.calls();
            let is_kept = reply.is_kept(&answer, &tool_calls);
            for item in answer.output.iter().filter(|_| is_kept) {
                reply.note_item(self.add_item(item.clone()));
            }
            if reply.take_folded() {
                instructions::mark_stale(instructions);
            }
            self.write_answer(&answer);
            for (call, left) in tool_calls.iter().zip((0..tool_calls.len()).rev()) {
                let output = reply
                    .refuse_call()
                    .unwrap_or_else(|| self.run_call(call, &mut reply, (instructions, down), &settings));
                self.add_output(&call.id, &reply.to_output(output, left));
            }
            if !reply.next_round(&answer, &tool_calls) {
                break reply.to_ending(&answer);
            }
        };
        if has_voice {
            self.add_passages(reply.take_passages(true));
            self.board.lock().job.close_voice();
            self.board.raise();
        }
        self.set_current(None);
        match ending {
            Ok(()) => self.board.tell(|state| state.end_answer()),
            Err(fault) => {
                log!("chat: the turn came to nothing: {fault}");
                self.fail(&fault);
            }
        }
        self.add_acts(reply.into_acts());
    }

    fn run_call(
        &self,
        call: &Call,
        reply: &mut Reply,
        (instructions, down): (&mut Option<Instructions>, &NetworkDown),
        settings: &Settings,
    ) -> String {
        let Some(tool_call) = tools::parse_tool_call(&call.name, &call.arguments, settings.tools) else {
            log!("{}", calls::to_unknown_call_line(&call.name));
            reply.note_call(None);
            return UNKNOWN.into();
        };
        log!("{}", calls::to_called_line(&call.name));
        let refusal = self.read_store(|store| calls::to_refusal(&tool_call, &store.thread));
        let (output, act) = match refusal.map_or_else(|| calls::to_step(&tool_call, settings), Step::Refuse) {
            Step::Search { query, has_papers } => {
                let memory = self.read_store(|store| store.memory.clone());
                let papers = if has_papers { read::papers(&self.job.data) } else { Vec::new() };
                (recall::search(query, &memory, &files::every_day(&self.job.data), &papers), None)
            }
            Step::Read { target, day } => {
                let readout = |kind| self.readout(Asked::Device(kind)).told;
                (read::target(&self.job.data, &self.account, (target, day), settings, readout), None)
            }
            Step::Ask(asked) => calls::to_asked_answer(&tool_call, self.readout(asked)),
            Step::Effects(answer, effects) => {
                self.make_effects(effects, instructions);
                (answer.into(), None)
            }
            Step::Forget(which) => {
                let memory = self.read_store(|store| store.memory.clone());
                calls::to_forget_answer(which, &memory, &files::talk_days(&self.job.data))
            }
            Step::Remember(call) => {
                let (answer, is_refused) = self.remember(call, instructions);
                reply.note_refusal(is_refused);
                (answer, None)
            }
            Step::Refuse(answer) => {
                reply.note_refusal(true);
                (answer.into(), None)
            }
            Step::Web(query) => {
                let refusal = reply.take_search().map(String::from);
                (refusal.unwrap_or_else(|| self.search_web(query, down)), None)
            }
            Step::Page(address) => {
                let refusal = reply.take_page().map(String::from);
                (refusal.unwrap_or_else(|| self.open_page(address, down)), None)
            }
            Step::Answer(answer, act) => (answer.into(), Some(act)),
            Step::Hue(call) => (hue::run(&self.job.data, call.clone(), down), None),
            Step::Picture(call) => (self.show_picture(call.clone(), down), None),
        };
        if let Some(act) = act {
            reply.add_act(act);
        }
        reply.note_call(Some(&tool_call));
        output
    }

    // The memory's answer to a call, and whether it refuses it.
    fn remember(&self, call: &MemoryCall, instructions: &mut Option<Instructions>) -> (String, bool) {
        let today = Moment::from_seconds(clock::local());
        let (answer, effects) = self.change_store(|store| {
            let (is_meeting, memory) = (store.is_meeting(), &mut store.memory);
            let previous_name = memory.robot_name().map(String::from);
            let answer = calls::apply_to_memory(call, memory, &today, is_meeting);
            files::write_memory(&self.job.data, memory);
            let has_enough = calls::knows_enough(memory);
            (answer, calls::effects_of(call, previous_name.as_deref(), memory.robot_name(), has_enough, is_meeting))
        });
        self.make_effects(effects, instructions);
        answer
    }

    fn make_effects(&self, effects: Vec<Effect>, instructions: &mut Option<Instructions>) {
        for effect in effects {
            match effect {
                Effect::Renamed => self.post_identity(),
                Effect::Milestone(milestone) => self.add_milestone(milestone),
                Effect::Onboarded => self.mark_onboarded(),
                Effect::Stale => instructions::mark_stale(instructions),
            }
        }
    }

    fn mark_onboarded(&self) {
        self.change_store(|store| {
            if let Some(state) = store.robot.as_mut() {
                state.is_onboarded = true;
                files::write_state(&self.job.data, state);
            }
        });
        log!("{MET_LINE}");
    }

    fn readout(&self, asked: Asked) -> Answered<Found> {
        self.board.lock().job.ask_readout(asked);
        self.board.raise();
        self.board.wait(|state| state.job.readout_answer.take())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::net::served::{Connection, head, listen, serve_answers};
    use crate::openai::{Account, lend_key};
    use crate::storage::{Data, scratch};
    use crate::sync::Board;
    use crate::wifi::radio::tests::{hold, unanswered, up, without_networks};
    use r1_funcore::base::json::{text_at, unescape, value_at};
    use r1_funcore::codec::http::Target;
    use r1_funcore::domain::camera::Shot;
    use r1_funcore::domain::cause::Cause;
    use r1_funcore::domain::chat::THREAD_FILE;
    use r1_funcore::domain::voice::{Phase, Voice};
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::chat::request::function_output;
    use r1_funcore::openai::provider::{KeyKind, Provider};
    use r1_funcore::storage::{CHAT_PRIVATE, OPENAI};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    const STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

    // The conversation with its files in a scratch directory, answered by that provider.
    pub(in crate::chat) fn shared(name: &str, provider: Provider) -> (Shared<Robot>, PathBuf) {
        let root = scratch(name);
        let account = Account::new(Data::with_root(&root), without_networks().online());
        let board = Board::new(Voice::new(true)).unwrap();
        let shared = Shared { board, account, job: Robot { data: Data::with_root(&root) } };
        let terms = Terms { provider, ..Terms::default() };
        shared.account.set_terms(terms);
        shared.board.lock().job.settings.terms = terms;
        assert!(shared.is_ready());
        (shared, root)
    }

    // The same with a key to DeepInfra, and none to Brave.
    pub(in crate::chat) fn deepinfra(name: &str) -> (Shared<Robot>, PathBuf) {
        let (shared, root) = shared(name, Provider::DeepInfra);
        shared.job.data.put(OPENAI, KeyKind::DeepInfra.file(), b"Fake0DeepInfraKey_-9").unwrap();
        (shared, root)
    }

    pub(in crate::chat) fn say(
        shared: &Shared<Robot>,
        conversation: &mut Conversation,
        words: &str,
        photo: Option<Shot>,
    ) {
        let input = Input::Message { query: Query::Text(words.into()), cut_reply: None, photo };
        shared.run_turn(&mut None, vec![input], (conversation, &up()));
    }

    pub(in crate::chat) fn at(shared: &Shared<Robot>, target: &Target) -> Conversation {
        Conversation::at(&shared.account, &up(), target)
    }

    pub(in crate::chat) fn thread_of(shared: &Shared<Robot>) -> String {
        let kept = shared.job.data.text(CHAT_PRIVATE, THREAD_FILE).unwrap().unwrap_or_default();
        assert_eq!(kept, shared.read_store(|store| store.thread.to_text()), "the file holds what the turns go by");
        kept
    }

    pub(in crate::chat) fn phase(shared: &Shared<Robot>) -> Phase {
        shared.board.take(|state| state.take_report()).phase
    }

    pub(in crate::chat) fn message(text: &str) -> String {
        format!(
            "{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}"
        )
    }

    fn call(name: &str, id: &str, arguments: &str) -> String {
        format!("{{\"type\":\"function_call\",\"name\":\"{name}\",\"call_id\":\"{id}\",\"arguments\":\"{arguments}\"}}")
    }

    fn delta(text: &str) -> String {
        format!("data: {{\"type\":\"response.output_text.delta\",\"delta\":\"{text}\"}}\n\n")
    }

    fn done(output: &[String]) -> String {
        format!(
            "data: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\",\"output\":[{}],\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}}}}}}\n\n",
            output.join(",")
        )
    }

    pub(in crate::chat) fn answer(output: &[String]) -> Vec<u8> {
        format!("{STREAM_HEAD}{}", done(output)).into_bytes()
    }

    #[test]
    fn fold_due_once_a_turn_is_over() {
        let (shared, root) = deepinfra("chat-due");
        let (target, _requests) = serve_answers("/deepinfra", vec![answer(&[message("Yes.")])]);
        let mut stay = Some((at(&shared, &target), hold(&unanswered())));
        shared.board.lock().set_wanted(true);
        assert!(!shared.board.lock().take_fold_due());
        let input = Input::Message { query: Query::Text("Well?".into()), cut_reply: None, photo: None };
        shared.job.turn(&shared, &mut stay, vec![input]);
        assert!(shared.board.lock().take_fold_due() && thread_of(&shared).contains("Yes."));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn provider_read_once_a_turn() {
        let (shared, root) = deepinfra("chat-provider");
        let (target, requests) = serve_answers("/deepinfra", vec![answer(&[message("Yes.")])]);
        let mut stay = Some((at(&shared, &target), hold(&unanswered())));
        stay.as_mut().unwrap().0.provider = Provider::OpenAi;
        // The turn goes by the settings it began under, and asks the account no more.
        shared.account.set_terms(Terms::default());
        let input = Input::Message { query: Query::Text("Well?".into()), cut_reply: None, photo: None };
        shared.job.turn(&shared, &mut stay, vec![input]);
        assert_eq!(requests.recv_timeout(Duration::from_secs(10)).map(|requests| requests.len()), Ok(1));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tool_loop_with_a_photo() {
        let (shared, root) = deepinfra("chat-loop");
        let thought =
            "{\"type\":\"reasoning\",\"summary\":[],\"content\":[{\"type\":\"reasoning_text\",\"text\":\"Hm.\"}]}";
        let first = [
            thought.into(),
            call("search_memory", "call_1", "{\\\"query\\\":\\\"tea\\\"}"),
            call("search_web", "call_2", "{\\\"query\\\":\\\"tea\\\"}"),
            call("change_setting", "call_3", "{\\\"setting\\\":\\\"robot_model\\\",\\\"value\\\":\\\"gpt-6-luna\\\"}"),
        ];
        let second = [call("read_device", "call_4", "{\\\"what\\\":\\\"settings\\\",\\\"day\\\":null}")];
        let (target, requests) =
            serve_answers("/deepinfra", vec![answer(&first), answer(&second), answer(&[message("A cup.")])]);
        say(&shared, &mut at(&shared, &target), "What is this?", Some(Shot { jpeg: b"foo".to_vec() }));
        let requests = requests.recv().unwrap();
        let bodies: Vec<String> = requests.into_iter().map(|(_, _, body)| String::from_utf8(body).unwrap()).collect();
        assert_eq!(bodies.len(), 3);
        assert!(bodies.iter().all(|body| body.contains("base64,Zm9v")), "each round sees the photo");
        assert!(
            bodies.iter().all(|body| !body.contains("web_search") && !body.contains("\"name\":\"search_web\",\"desc")),
            "without a key no search is offered"
        );
        assert!(bodies[0].contains("Web search: you have none now"), "and the model is told why");
        let kept = thread_of(&shared);
        assert!(!kept.contains("base64") && kept.contains(thought));
        for (id, told) in [
            ("call_1", ""),
            ("call_2", "Not searched: the device holds no key to Brave."),
            ("call_3", "Not changed: on DeepInfra only the user picks the models"),
        ] {
            let output = format!("{{\"type\":\"function_call_output\",\"call_id\":\"{id}\",\"output\":\"{told}");
            assert!(bodies[1].contains(&output) && kept.contains(&output), "{id}: {kept}");
        }
        assert!(bodies[2].contains("- AI service: DeepInfra") && kept.ends_with(&format!("{}\n", message("A cup."))));
        let report = shared.board.take(|state| state.take_report());
        assert_eq!(report.phase, Phase::Idle);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn thread_keeps_no_id_of_deepinfras() {
        let (shared, root) = deepinfra("chat-ids");
        let with_id = |item: String, id: &str| item.replacen('{', &format!("{{\"id\":\"{id}\","), 1);
        let arguments = "{\\\"query\\\":\\\"\\\\\\\"id\\\\\\\":7\\\"}";
        let told = "It says \\\"id\\\": 7.";
        let first = [with_id(call("search_memory", "call_1", arguments), "fc_1")];
        let second = [with_id(message(told), "msg_1")];
        let (target, requests) = serve_answers("/deepinfra", vec![answer(&first), answer(&second)]);
        say(&shared, &mut at(&shared, &target), "Which?", None);
        let kept = thread_of(&shared);
        assert!(kept.lines().all(|item| value_at(item, &["id"]).is_none()), "{kept}");
        assert!(kept.contains(arguments) && kept.contains(told), "what is said of an id stays: {kept}");
        let calls: Vec<Option<&str>> = kept.lines().map(|item| text_at(item, &["call_id"])).collect();
        assert_eq!(calls, [None, Some("call_1"), Some("call_1"), None], "the call and its output stay paired");
        let body = String::from_utf8(requests.recv().unwrap()[1].2.clone()).unwrap();
        assert!(!body.contains("fc_1") && body.contains(arguments), "nor does the next round send it");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn searches_of_a_turn_capped() {
        let (shared, root) = deepinfra("chat-searches");
        let search = |id: usize| call("search_web", &format!("call_{id}"), "{\\\"query\\\":\\\"tea\\\"}");
        let first: Vec<String> = (1..=5).map(search).collect();
        let second: Vec<String> = (6..=9).map(search).collect();
        let done = || answer(&[message("Tea.")]);
        let answers = vec![answer(&first), answer(&second), done(), answer(&[search(10)]), done()];
        let (target, _requests) = serve_answers("/deepinfra", answers);
        let mut conversation = at(&shared, &target);
        say(&shared, &mut conversation, "Search.", None);
        say(&shared, &mut conversation, "Again.", None);
        let kept = thread_of(&shared);
        // Without a key every search that is still tried comes to the same answer, and Brave is asked for none.
        let is_tried: Vec<bool> = kept
            .lines()
            .filter_map(|item| text_at(item, &["output"]))
            .map(|output| output.contains("the device holds no key"))
            .collect();
        assert_eq!(
            is_tried,
            [true, true, true, true, true, true, true, true, false, true],
            "the ninth is not, though it comes a round later, and the next turn starts anew"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    // The turn's most rounds of a model that calls in each, the last of them with that text as well.
    fn endless(last: &str) -> Vec<Vec<u8>> {
        let remember = |round: usize| call("search_memory", &format!("call_{round}"), "{\\\"query\\\":\\\"tea\\\"}");
        let words = |round: usize| if round == 24 { message(last) } else { message("") };
        (1..=24).map(|round| answer(&[words(round), remember(round)])).collect()
    }

    fn is_paired(kept: &str) -> bool {
        !Thread::parse(kept).needs_rewrite(kept)
    }

    // The turn at DeepInfra whose model gives those answers: its requests' bodies, how it ended, and the thread it left.
    fn turn_of(name: &str, answers: Vec<Vec<u8>>) -> (Vec<String>, Phase, String) {
        let (shared, root) = deepinfra(name);
        let (target, requests) = serve_answers("/deepinfra", answers);
        say(&shared, &mut at(&shared, &target), "Search on.", None);
        let bodies =
            requests.recv().unwrap().into_iter().map(|(_, _, body)| String::from_utf8(body).unwrap()).collect();
        let (phase, kept) = (phase(&shared), thread_of(&shared));
        assert!(is_paired(&kept), "{kept}");
        std::fs::remove_dir_all(root).unwrap();
        (bodies, phase, kept)
    }

    const NO_CALLS: &str = "\"tool_choice\":\"none\"";

    #[test]
    fn last_round_offers_the_same_and_takes_no_call() {
        let (bodies, phase, kept) = turn_of("chat-endless", endless("That is all."));
        assert_eq!(phase, Phase::Idle);
        assert!(kept.contains("That is all."), "{kept}");
        let may_call: Vec<bool> = bodies.iter().map(|body| !body.contains(NO_CALLS)).collect();
        assert_eq!((may_call.len(), may_call.iter().position(|may_call| !may_call)), (24, Some(23)));
        let head = |body: &str| {
            (value_at(body, &["input", "content"]).map(String::from), value_at(body, &["tools"]).map(String::from))
        };
        assert_eq!(head(&bodies[23]), head(&bodies[0]), "the instructions and the tools stay, which are cached");
        let told = "answer the user now from what you have";
        assert!(bodies[23].contains(told) && !bodies[22].contains(told), "the last output tells it");
    }

    #[test]
    fn wordless_last_round_asked_once_more() {
        let rescued = [endless(""), vec![answer(&[message("Here.")])]].concat();
        let (bodies, phase, kept) = turn_of("chat-rescued", rescued);
        assert!(bodies.len() == 25 && bodies[24].contains(NO_CALLS));
        assert!(phase == Phase::Idle && kept.ends_with(&format!("{}\n", message("Here."))), "{kept}");
        let failed = [endless(""), vec![answer(&[message(" "), call("search_memory", "call_25", "{}")])]].concat();
        let (bodies, phase, _) = turn_of("chat-wordless", failed);
        assert_eq!(bodies.len(), 25, "once a turn");
        assert!(matches!(phase, Phase::Failed(_)), "the owner hears that nothing came of it");
    }

    #[test]
    fn empty_answer_after_a_call_asked_once_more() {
        let remember = || answer(&[call("search_memory", "call_1", "{\\\"query\\\":\\\"tea\\\"}")]);
        let empty = || answer(&[message("")]);
        let (bodies, phase, kept) =
            turn_of("chat-early-rescued", vec![remember(), empty(), answer(&[message("Here.")])]);
        assert_eq!((bodies.len(), phase), (3, Phase::Idle));
        assert_eq!(bodies[2], bodies[1], "the same is asked");
        assert!(kept.contains(&message("Here.")) && !kept.contains(&message("")), "{kept}");
        let (bodies, phase, _) = turn_of("chat-early-empty", vec![remember(), empty(), empty()]);
        assert!(bodies.len() == 3 && matches!(phase, Phase::Failed(_)), "no silence that looks like an end");
    }

    #[test]
    fn empty_last_answer_leaves_nothing() {
        let answers = [&endless("")[..23], &[answer(&[message("")]), answer(&[message("Here.")])]].concat();
        let (bodies, _, kept) = turn_of("chat-empty", answers);
        assert_eq!(bodies[24], bodies[23], "the same is asked, not what comes after nothing");
        assert_eq!(kept.matches(&message("")).count(), 23, "{kept}");
    }

    #[test]
    fn cut_call_answered_and_kept_whole() {
        let (shared, root) = deepinfra("chat-cut");
        let cut = call("save_memory", "call_1", "{\\\"content\\\":\\\"Likes te");
        let (target, requests) = serve_answers("/deepinfra", vec![answer(&[cut]), answer(&[message("Again?")])]);
        say(&shared, &mut at(&shared, &target), "I like tea.", None);
        let body = String::from_utf8(requests.recv().unwrap()[1].2.clone()).unwrap();
        for text in [body, thread_of(&shared)] {
            assert!(!text.contains("Likes te") && text.contains("\"arguments\":\"{}\""), "{text}");
            assert!(
                text.contains(&format!("\"call_id\":\"call_1\",\"output\":\"{UNKNOWN}\"")),
                "told as it was: {text}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn broken_answer_leaves_a_thread_that_goes_on() {
        let (shared, root) = deepinfra("chat-broken");
        let broken = [STREAM_HEAD, &delta("Half an ans")].concat().into_bytes();
        let (target, requests) = serve_answers("/deepinfra", vec![broken, answer(&[message("Whole.")])]);
        let mut conversation = at(&shared, &target);
        say(&shared, &mut conversation, "First?", None);
        assert!(matches!(phase(&shared), Phase::Failed(_)));
        let kept = thread_of(&shared);
        assert!(kept.contains("First?") && !kept.contains("Half"), "{kept}");
        say(&shared, &mut conversation, "Second?", None);
        let body = String::from_utf8(requests.recv().unwrap()[1].2.clone()).unwrap();
        assert!(body.contains("First?") && body.contains("Second?") && !body.contains("Half"));
        assert!(thread_of(&shared).contains("Whole."));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hushed_reply_is_kept_and_said_no_more() {
        let (shared, root) = deepinfra("chat-hushed");
        let (target, listener) = listen("/deepinfra");
        let (sender, receiver) = mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let mut connection = Connection::accept(&listener);
            head(&mut connection).unwrap();
            connection.write_all([STREAM_HEAD, &delta("One. ")].concat().as_bytes()).unwrap();
            connection.flush().unwrap();
            receiver.recv().unwrap();
            connection.write_all([delta("Two."), done(&[message("One. Two.")])].concat().as_bytes()).unwrap();
        });
        thread::scope(|scope| {
            scope.spawn(|| say(&shared, &mut at(&shared, &target), "Count.", None));
            crate::sync::tests::wait_until(|| shared.board.lock().voice().is_some());
            shared.hush();
            sender.send(()).unwrap();
        });
        server.join().unwrap();
        assert_eq!(shared.board.lock().voice(), None, "the voice stays silent for the rest");
        assert!(thread_of(&shared).contains("One. Two."), "and the model knows what it wrote");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_key_fails_the_turn_by_its_name() {
        let (shared, root) = shared("chat-no-key", Provider::DeepInfra);
        say(&shared, &mut Conversation::new(&shared.account, &up()), "Hi", None);
        assert_eq!(phase(&shared), Phase::Failed(Cause::NoKey(KeyKind::DeepInfra)));
        std::fs::remove_dir_all(root).unwrap();
    }

    // Fills the thread past what is sent to DeepInfra's default model.
    pub(in crate::chat) fn fill(shared: &Shared<Robot>) {
        for at in 0..60 {
            shared.add_item(user_message(&format!("Question {at}. {}", "x".repeat(10_000)), &[]));
            shared.add_item(message(&format!("Answer {at}.")));
        }
    }

    #[test]
    fn long_thread_cut_before_a_deepinfra_turn() {
        let (shared, root) = deepinfra("chat-long");
        fill(&shared);
        let (target, requests) = serve_answers("/deepinfra", vec![answer(&[message("Hi.")])]);
        say(&shared, &mut at(&shared, &target), "And now?", None);
        let body = String::from_utf8(requests.recv().unwrap()[0].2.clone()).unwrap();
        for text in [body, thread_of(&shared)] {
            assert!(!text.contains("Question 0.") && !text.contains("Answer 30."), "the older half goes");
            assert!(text.contains("Question 59.") && text.contains("And now?"), "the newest stays");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn openai_thread_never_cut() {
        let (shared, root) = shared("chat-uncut", Provider::OpenAi);
        fill(&shared);
        let kept = thread_of(&shared);
        shared.trim_thread(&mut None, Provider::OpenAi);
        assert_eq!(thread_of(&shared), kept, "OpenAI folds the thread itself");
        std::fs::remove_dir_all(root).unwrap();
    }

    // Two turns at the real services, one that needs a tool and one that needs a search; run by hand.
    #[test]
    #[ignore]
    fn live_deepinfra_turns() {
        let (shared, root) = shared("chat-live", Provider::DeepInfra);
        let _keys = [
            lend_key(&root, KeyKind::DeepInfra, "DEEPINFRA_API_KEY"),
            lend_key(&root, KeyKind::Brave, "BRAVE_API_KEY"),
        ];
        let mut conversation = Conversation::new(&shared.account, &up());
        for (words, function) in [
            ("Read the device's settings: which theme is set, and which AI service does the work?", "read_device"),
            ("Search the web: which version of the Rust compiler is the newest stable one?", "search_web"),
        ] {
            say(&shared, &mut conversation, words, None);
            let kept = thread_of(&shared);
            println!("{}", kept.lines().last().unwrap());
            assert_eq!(phase(&shared), Phase::Idle);
            assert!(kept.lines().any(|item| text_at(item, &["name"]) == Some(function)), "{kept}");
            assert!(kept.lines().all(|item| value_at(item, &["id"]).is_none()), "{kept}");
        }
        // The last turn's end as its last round would have asked for it: behind the output of its last call.
        let search = Search::Brave(None);
        let tools = tools::request_tools(Tools::default(), &search, None);
        let (told, thread) = shared.read_context(&mut None, (Tools::default(), &search));
        let mut reply = Reply::new(false);
        (1..24).for_each(|_| reply.begin_round(String::new(), Provider::DeepInfra));
        let mut items = thread.to_sent(&[]);
        let output = |item: &str| text_at(item, &["output"]).map(unescape);
        items.truncate(items.iter().rposition(|item| output(item).is_some()).unwrap() + 1);
        let last = items.pop().unwrap();
        let last = function_output(text_at(last, &["call_id"]).unwrap(), &reply.to_output(output(last).unwrap(), 0));
        items.push(&last);
        reply.begin_round(String::new(), Provider::DeepInfra);
        let answer = conversation.turn((&told, &items, &tools), reply.round(), |_| {}).unwrap();
        println!("{} calls, {:?}", answer.calls().len(), answer.text());
        assert!(!answer.text().contains("DSML"), "the model's own marks of a call are no words");
        let days = files::every_day(&shared.job.data);
        let kinds: Vec<EntryKind> = days[0].1.iter().map(|entry| entry.kind).collect();
        assert!(kinds.contains(&EntryKind::Searches) && kinds.contains(&EntryKind::Sources), "{kinds:?}");
        println!("{:?}", shared.account.ledger().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}
