//! The menus of the launch page, and what comes of them.

use std::path::PathBuf;

use super::dialog::Dialog;
use super::launch_page::{Destination, LaunchPage};
use super::layout::Rect;
use super::page::{Command, Context, Effect, MenuId, Pick, Prompt};
use super::popup::MenuItem;
use crate::launcher::{Entry, Rights};
use crate::text::{self, Lang, Text, t};

/// What a menu, a question or the choice of a file is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// By its ID.
    Entry(u32),
    Group(usize),
    /// By its ID.
    Workspace(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Run,
    RunAsAdmin,
    OpenTerminal,
    Reveal,
    Rename,
    Arguments,
    StartIn,
    Rights,
    MoveToGroup,
    Remove,
    NewGroup,
    MoveForward,
    MoveBack,
    SortByRuns,
    RemoveGroup,
    Open,
    PutBack,
    Update,
    Edit,
    RemoveWorkspace,
}

#[derive(Default)]
pub struct Asked {
    pub target: Option<Target>,
    /// The choices of the open menu.
    offered: Vec<Action>,
    /// A second menu opens in the same place.
    anchor: Rect,
}

const RIGHTS: [(Rights, Text); 3] = [
    (Rights::Shared, Text::SharedRights),
    (Rights::Normal, Text::NormalRights),
    (Rights::Admin, Text::AdminRights),
];

fn ask(prompt: Prompt, title: Text, text: String, input: Option<String>, ok: Text, lang: Lang) -> Effect {
    let dialog = Dialog {
        title: t(lang, title).into(),
        text: Some(text).filter(|text| !text.is_empty()).into_iter().collect(),
        input,
        ok: t(lang, ok).into(),
        cancel: Some(t(lang, Text::Cancel).into()),
        ..Dialog::default()
    };
    Effect::Run(Command::Ask { prompt, dialog })
}

fn items(labels: &[Text], lang: Lang) -> Vec<MenuItem> {
    labels.iter().map(|label| MenuItem::new(t(lang, *label), false)).collect()
}

pub fn ask_new_group(lang: Lang) -> Effect {
    ask(Prompt::NewGroup, Text::NewGroup, String::new(), Some(String::new()), Text::Ok, lang)
}

pub fn add_menu(anchor: Rect, lang: Lang) -> Effect {
    let items = items(&[Text::AddProgram, Text::AddFolderEntry], lang);
    Effect::Run(Command::Menu { id: MenuId::AddEntry, anchor, items })
}

impl LaunchPage {
    fn target(&self) -> Option<&Entry> {
        match self.asked.target {
            Some(Target::Entry(id)) => self.launcher.entry(id),
            _ => None,
        }
    }

    fn target_mut(&mut self) -> Option<&mut Entry> {
        match self.asked.target {
            Some(Target::Entry(id)) => self.launcher.entry_mut(id),
            _ => None,
        }
    }

    /// Its place, while it is still there.
    fn target_group(&self) -> Option<usize> {
        match self.asked.target {
            Some(Target::Group(i)) if i < self.launcher.groups.len() => Some(i),
            _ => None,
        }
    }

    /// Its ID, while it is still there.
    fn target_workspace(&self) -> Option<u32> {
        match self.asked.target {
            Some(Target::Workspace(id)) => self.workspaces.get(id).map(|workspace| workspace.id),
            _ => None,
        }
    }

    /// The groups the entry is not in.
    fn other_groups(&self) -> Vec<usize> {
        let Some(Target::Entry(id)) = self.asked.target else { return vec![] };
        let groups = self.launcher.groups.iter().enumerate();
        groups.filter(|(_, group)| group.entries.iter().all(|entry| entry.id != id)).map(|(i, _)| i).collect()
    }

    fn actions(&self) -> Vec<(Action, Text)> {
        if let Some(entry) = self.target() {
            let is_program = entry.is_program();
            let mut actions = vec![(Action::Run, if is_program { Text::Run } else { Text::Open })];
            if is_program {
                actions.push((Action::RunAsAdmin, Text::RunOnceAsAdmin));
            }
            if entry.is_folder {
                actions.push((Action::OpenTerminal, Text::OpenTerminal));
            }
            actions.extend([(Action::Reveal, Text::ShowInFolder), (Action::Rename, Text::Rename)]);
            if is_program {
                actions.extend([
                    (Action::Arguments, Text::Arguments),
                    (Action::StartIn, Text::StartIn),
                    (Action::Rights, Text::RunAs),
                ]);
            }
            if self.launcher.groups.len() > 1 {
                actions.push((Action::MoveToGroup, Text::MoveToGroup));
            }
            actions.push((Action::Remove, Text::Remove));
            return actions;
        }
        if let Some(i) = self.target_workspace().and_then(|id| self.workspaces.place_of(id)) {
            let mut actions = vec![
                (Action::Open, Text::Open),
                (Action::PutBack, Text::PutBack),
                (Action::Update, Text::UpdateWorkspace),
                (Action::Edit, Text::Edit),
                (Action::Rename, Text::Rename),
            ];
            if i > 0 {
                actions.push((Action::MoveForward, Text::MoveForward));
            }
            if i + 1 < self.workspaces.list.len() {
                actions.push((Action::MoveBack, Text::MoveBack));
            }
            actions.push((Action::RemoveWorkspace, Text::Delete));
            return actions;
        }
        let Some(i) = self.target_group() else { return vec![] };
        let mut actions = vec![(Action::NewGroup, Text::NewGroup), (Action::Rename, Text::Rename)];
        if i > 0 {
            actions.push((Action::MoveForward, Text::MoveForward));
        }
        if i + 1 < self.launcher.groups.len() {
            actions.push((Action::MoveBack, Text::MoveBack));
        }
        if self.launcher.groups[i].entries.len() > 1 {
            actions.push((Action::SortByRuns, Text::SortByRuns));
        }
        if self.launcher.groups.len() > 1 {
            actions.push((Action::RemoveGroup, Text::RemoveGroup));
        }
        actions
    }

    pub fn open_menu(&mut self, target: Target, x: f32, y: f32, lang: Lang) -> Effect {
        self.asked.target = Some(target);
        self.asked.anchor = Rect::new(x, y, 0.0, 0.0);
        let (offered, labels): (Vec<_>, Vec<_>) = self.actions().into_iter().unzip();
        self.asked.offered = offered;
        let id = match target {
            Target::Entry(_) => MenuId::Entry,
            Target::Group(_) => MenuId::Group,
            Target::Workspace(_) => MenuId::Workspace,
        };
        Effect::Run(Command::Menu { id, anchor: self.asked.anchor, items: items(&labels, lang) })
    }

    fn second_menu(&self, id: MenuId, items: Vec<MenuItem>) -> Effect {
        Effect::Run(Command::Menu { id, anchor: self.asked.anchor, items })
    }

    fn act_on_entry(&mut self, action: Action, cx: &mut Context) -> Effect {
        let Some(entry) = self.target().cloned() else { return Effect::Redraw };
        let lang = cx.lang;
        match action {
            Action::Run => self.run(entry.id, false, cx),
            Action::RunAsAdmin => self.run(entry.id, true, cx),
            Action::OpenTerminal => {
                let (terminal, mode) = (cx.config.terminal.clone(), cx.config.open_mode);
                Effect::Run(Command::Open { dirs: vec![entry.path], terminal, mode })
            }
            Action::Reveal => Effect::Run(Command::Reveal(entry.path)),
            Action::Rename => {
                ask(Prompt::EntryName, Text::Rename, String::new(), Some(entry.name), Text::Ok, lang)
            }
            Action::Arguments => {
                ask(Prompt::EntryArguments, Text::Arguments, entry.name, Some(entry.args), Text::Ok, lang)
            }
            Action::StartIn => {
                let is_own = entry.dir.as_os_str().is_empty();
                let mut items = vec![MenuItem::new(t(lang, Text::OwnFolder), is_own)];
                if !is_own {
                    items.push(MenuItem::new(entry.dir.to_string_lossy(), true));
                }
                items.push(MenuItem::new(t(lang, Text::ChooseFolder), false));
                self.second_menu(MenuId::EntryStartIn, items)
            }
            Action::Rights => {
                let item = |(rights, label)| MenuItem::new(t(lang, label), rights == entry.rights);
                self.second_menu(MenuId::EntryRights, RIGHTS.map(item).into())
            }
            Action::MoveToGroup => {
                let name = |i: usize| MenuItem::new(self.launcher.groups[i].name.clone(), false);
                self.second_menu(MenuId::EntryGroup, self.other_groups().into_iter().map(name).collect())
            }
            Action::Remove => {
                let why = format!("{} · {}", entry.name, t(lang, Text::AskRemoveWhy));
                ask(Prompt::EntryRemove, Text::AskRemove, why, None, Text::Remove, lang)
            }
            _ => Effect::Redraw,
        }
    }

    fn act_on_group(&mut self, action: Action, lang: Lang) -> Effect {
        let Some(i) = self.target_group() else { return Effect::Redraw };
        let group = &mut self.launcher.groups[i];
        match action {
            Action::NewGroup => ask_new_group(lang),
            Action::Rename => {
                let name = Some(group.name.clone());
                ask(Prompt::GroupName, Text::GroupName, String::new(), name, Text::Ok, lang)
            }
            Action::SortByRuns => {
                group.sort_by_runs();
                Effect::SaveEntries
            }
            Action::RemoveGroup if group.entries.is_empty() => self.remove_group(i),
            Action::RemoveGroup => {
                let what = format!("{} · {}", group.name, text::removed_with_it(lang, group.entries.len()));
                ask(Prompt::GroupRemove, Text::AskRemoveGroup, what, None, Text::Delete, lang)
            }
            Action::MoveForward | Action::MoveBack => {
                let to = if action == Action::MoveBack { i + 1 } else { i.saturating_sub(1) };
                if to < self.launcher.groups.len() {
                    self.launcher.groups.swap(i, to);
                    self.groups_moved(|group| match group {
                        _ if group == i => to,
                        _ if group == to => i,
                        _ => group,
                    });
                }
                Effect::SaveEntries
            }
            _ => Effect::Redraw,
        }
    }

    fn act_on_workspace(&mut self, action: Action, lang: Lang) -> Effect {
        let place = self.target_workspace().and_then(|id| self.workspaces.place_of(id));
        let Some(i) = place else { return Effect::Redraw };
        let list = &mut self.workspaces.list;
        let (id, name) = (list[i].id, list[i].name.clone());
        match action {
            Action::Open | Action::PutBack => {
                self.forget_message();
                Effect::Run(Command::OpenWorkspace(id, action == Action::PutBack))
            }
            Action::Update | Action::Edit => {
                Effect::Run(Command::EditWorkspace(id, action == Action::Update))
            }
            Action::Rename => {
                ask(Prompt::WorkspaceName, Text::WorkspaceName, String::new(), Some(name), Text::Ok, lang)
            }
            Action::RemoveWorkspace => {
                let what = format!("{name} · {}", t(lang, Text::AskRemoveWorkspaceWhy));
                ask(Prompt::WorkspaceRemove, Text::AskRemoveWorkspace, what, None, Text::Delete, lang)
            }
            Action::MoveForward | Action::MoveBack => {
                let to = if action == Action::MoveBack { i + 1 } else { i.saturating_sub(1) };
                if to < list.len() {
                    list.swap(i, to);
                }
                Effect::SaveWorkspaces
            }
            _ => Effect::Redraw,
        }
    }

    fn remove_group(&mut self, i: usize) -> Effect {
        // there is always one left
        if self.launcher.groups.len() > 1 {
            self.launcher.groups.remove(i);
            let last = self.launcher.groups.len() - 1;
            self.groups_moved(|group| if group > i { group - 1 } else { group.min(last) });
            self.show_group(self.group());
        }
        Effect::SaveEntries
    }

    pub fn chosen_in_menu(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        match menu {
            MenuId::AddEntry => return Effect::Run(Command::Pick(Pick::Entry { folder: index == 1 })),
            MenuId::Entry => return self.act_on_entry(self.asked.offered[index], cx),
            MenuId::Group => return self.act_on_group(self.asked.offered[index], cx.lang),
            MenuId::Workspace => return self.act_on_workspace(self.asked.offered[index], cx.lang),
            _ => {}
        }
        let to = self.other_groups().get(index).copied();
        let Some(entry) = self.target_mut() else { return Effect::Redraw };
        match menu {
            MenuId::EntryRights => entry.rights = RIGHTS[index].0,
            MenuId::EntryStartIn if index == 0 => entry.dir = PathBuf::new(),
            // the one that is set already
            MenuId::EntryStartIn if index == 1 && !entry.dir.as_os_str().is_empty() => {}
            MenuId::EntryStartIn => return Effect::Run(Command::Pick(Pick::StartIn)),
            MenuId::EntryGroup => {
                let id = entry.id;
                if let Some(to) = to {
                    self.launcher.move_entry(id, to, self.launcher.groups[to].entries.len());
                }
            }
            _ => return Effect::None,
        }
        Effect::SaveEntries
    }

    pub fn picked_a_file(&mut self, pick: Pick, path: PathBuf) -> Effect {
        match (pick, self.target_mut()) {
            (Pick::Entry { .. }, _) => {
                let to = Destination { at: self.at, group: self.group(), before: None };
                return Effect::Run(Command::AddEntries(vec![path], to));
            }
            (Pick::StartIn, Some(entry)) => entry.dir = path,
            (Pick::NewPlace { .. }, Some(entry)) => {
                entry.path = path;
                entry.icon = None;
                self.forget_message();
            }
            _ => return Effect::None,
        }
        Effect::SaveEntries
    }

    pub fn answered_question(&mut self, prompt: Prompt, answer: &str) -> Effect {
        let answer = answer.trim();
        let needs_name = [Prompt::EntryName, Prompt::GroupName, Prompt::NewGroup, Prompt::WorkspaceName];
        if answer.is_empty() && needs_name.contains(&prompt) {
            return Effect::Redraw;
        }
        match (prompt, self.asked.target) {
            (Prompt::NewGroup, _) => {
                let i = self.launcher.add_group(answer);
                self.show_group(i);
            }
            (Prompt::EntryRemove, Some(Target::Entry(id))) => {
                self.launcher.remove(id);
            }
            (Prompt::GroupRemove, _) => {
                return self.target_group().map_or(Effect::Redraw, |i| self.remove_group(i));
            }
            (Prompt::WorkspaceName | Prompt::WorkspaceRemove, Some(Target::Workspace(id))) => {
                match self.workspaces.get_mut(id) {
                    Some(workspace) if prompt == Prompt::WorkspaceName => workspace.name = answer.into(),
                    _ => self.workspaces.list.retain(|workspace| workspace.id != id),
                }
                return Effect::SaveWorkspaces;
            }
            (Prompt::GroupName, _) => {
                if let Some(i) = self.target_group() {
                    self.launcher.groups[i].name = answer.into();
                }
            }
            (prompt, _) => {
                let Some(entry) = self.target_mut() else { return Effect::Redraw };
                match prompt {
                    Prompt::EntryName => entry.name = answer.into(),
                    Prompt::EntryArguments => entry.args = answer.into(),
                    _ => return Effect::None,
                }
            }
        }
        Effect::SaveEntries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::ui::launch_page::tests::{page, with_context};
    use crate::workspace::Workspace;

    const ZH: Lang = Lang::Zh;

    fn labels(page: &mut LaunchPage, target: Target) -> Vec<String> {
        match page.open_menu(target, 5.0, 5.0, ZH) {
            Effect::Run(Command::Menu { items, .. }) => items.into_iter().map(|item| item.label).collect(),
            _ => vec![],
        }
    }

    /// Chooses these one after the other, the first one from the menu of the target.
    fn choose(page: &mut LaunchPage, target: Target, words: &[&str]) -> Effect {
        let mut effect = page.open_menu(target, 5.0, 5.0, ZH);
        for word in words {
            let Effect::Run(Command::Menu { id, items, .. }) = effect else { panic!("no menu with {word}") };
            let index = items.iter().position(|item| item.label == *word).unwrap_or_else(|| panic!("{word}"));
            effect = with_context(&mut Config::default(), |cx| page.chosen_in_menu(id, index, cx));
        }
        effect
    }

    fn names(page: &LaunchPage) -> Vec<String> {
        let groups = page.launcher.groups.iter();
        groups
            .map(|g| format!("{} {}", g.name, g.entries.iter().map(|e| e.name.as_str()).collect::<String>()))
            .collect()
    }

    #[test]
    fn a_menu_offers_what_makes_sense() {
        let mut page = page();
        let program = labels(&mut page, Target::Entry(1));
        assert_eq!(program.len(), 9);
        assert_eq!(program[..2], ["运行", "以管理员身份运行"]);
        assert_eq!(
            labels(&mut page, Target::Entry(3)),
            ["打开", "打开所在位置", "重命名", "移到分组", "移除"]
        );
        page.launcher.entry_mut(3).unwrap().is_folder = true;
        assert_eq!(labels(&mut page, Target::Entry(3))[1], "打开终端");
        assert_eq!(
            labels(&mut page, Target::Group(0)),
            ["新建分组", "重命名", "后移", "按使用次数排列", "删除分组"]
        );
        assert_eq!(labels(&mut page, Target::Group(1)), ["新建分组", "重命名", "前移", "后移", "删除分组"]);
        // the last group stays
        page.launcher.groups.truncate(1);
        assert_eq!(labels(&mut page, Target::Group(0)), ["新建分组", "重命名", "按使用次数排列"]);
        assert!(!labels(&mut page, Target::Entry(1)).contains(&"移到分组".to_string()));
        assert!(labels(&mut page, Target::Entry(99)).is_empty());
    }

    #[test]
    fn second_menus_change_the_entry() {
        let mut page = page();
        assert!(matches!(choose(&mut page, Target::Entry(2), &["运行权限", "管理员"]), Effect::SaveEntries));
        assert_eq!(page.launcher.entry(2).unwrap().rights, Rights::Admin);
        // the group it is in is not offered, so the second one is the third
        choose(&mut page, Target::Entry(2), &["移到分组", "游戏"]);
        assert_eq!(names(&page), ["日常 acde", "空的 ", "游戏 fb"]);

        let effect = choose(&mut page, Target::Entry(2), &["起始位置", "选择目录…"]);
        assert!(matches!(effect, Effect::Run(Command::Pick(Pick::StartIn))));
        page.picked_a_file(Pick::StartIn, r"E:\work".into());
        assert_eq!(page.launcher.entry(2).unwrap().dir, PathBuf::from(r"E:\work"));
        choose(&mut page, Target::Entry(2), &["起始位置", r"E:\work"]);
        assert_eq!(page.launcher.entry(2).unwrap().dir, PathBuf::from(r"E:\work"));
        choose(&mut page, Target::Entry(2), &["起始位置", "程序所在目录"]);
        assert_eq!(page.launcher.entry(2).unwrap().dir, PathBuf::new());
    }

    #[test]
    fn answers_belong_to_what_was_asked_about() {
        let mut page = page();
        page.open_menu(Target::Entry(4), 0.0, 0.0, ZH);
        page.answered_question(Prompt::EntryName, "  记事本 ");
        assert!(matches!(page.answered_question(Prompt::EntryName, "  "), Effect::Redraw));
        page.answered_question(Prompt::EntryArguments, " -a ");
        let entry = page.launcher.entry(4).unwrap();
        assert_eq!((entry.name.as_str(), entry.args.as_str()), ("记事本", "-a"));
        page.answered_question(Prompt::EntryArguments, "");
        assert_eq!(page.launcher.entry(4).unwrap().args, "");
        page.answered_question(Prompt::EntryRemove, "");
        assert!(page.launcher.entry(4).is_none());
        // it is gone, whoever still answers
        assert!(matches!(page.answered_question(Prompt::EntryName, "x"), Effect::Redraw));
        assert_eq!(names(&page), ["日常 abce", "空的 ", "游戏 f"]);
    }

    #[test]
    fn workspaces_are_changed_from_their_menu() {
        let mut page = page();
        for name in ["开发", "直播"] {
            page.workspaces.put(Workspace { name: name.into(), ..Workspace::default() });
        }
        let names = |page: &LaunchPage| {
            page.workspaces.list.iter().map(|workspace| workspace.name.clone()).collect::<Vec<_>>()
        };
        let first = Target::Workspace(1);
        assert_eq!(
            labels(&mut page, first),
            ["打开", "仅归位已打开的窗口", "更新为当前桌面", "编辑", "重命名", "后移", "删除"]
        );
        assert!(matches!(choose(&mut page, first, &["打开"]), Effect::Run(Command::OpenWorkspace(1, false))));
        let effect = choose(&mut page, first, &["仅归位已打开的窗口"]);
        assert!(matches!(effect, Effect::Run(Command::OpenWorkspace(1, true))));
        let effect = choose(&mut page, first, &["更新为当前桌面"]);
        assert!(matches!(effect, Effect::Run(Command::EditWorkspace(1, true))));
        assert!(matches!(choose(&mut page, first, &["后移"]), Effect::SaveWorkspaces));
        assert_eq!(names(&page), ["直播", "开发"]);
        assert!(labels(&mut page, first).contains(&"前移".to_string()));

        choose(&mut page, first, &["重命名"]);
        assert!(matches!(page.answered_question(Prompt::WorkspaceName, " "), Effect::Redraw));
        assert!(matches!(page.answered_question(Prompt::WorkspaceName, "日常"), Effect::SaveWorkspaces));
        assert_eq!(names(&page), ["直播", "日常"]);
        let Effect::Run(Command::Ask { prompt, dialog }) = choose(&mut page, first, &["删除"]) else {
            panic!()
        };
        assert!(dialog.text[0].starts_with("日常 · "));
        page.answered_question(prompt, "");
        assert_eq!(names(&page), ["直播"]);
        // it is gone
        assert!(labels(&mut page, first).is_empty());
        page.answered_question(Prompt::WorkspaceName, "x");
        assert_eq!(names(&page), ["直播"]);
    }

    #[test]
    fn groups_come_and_go() {
        let mut page = page();
        page.answered_question(Prompt::NewGroup, "工作");
        assert_eq!((names(&page).len(), page.group()), (4, 3));
        choose(&mut page, Target::Group(3), &["前移"]);
        assert_eq!((names(&page)[2].as_str(), page.group()), ("工作 ", 2));
        // an empty one goes without a question
        assert!(matches!(choose(&mut page, Target::Group(1), &["删除分组"]), Effect::SaveEntries));
        let asked = choose(&mut page, Target::Group(0), &["删除分组"]);
        let Effect::Run(Command::Ask { prompt, dialog }) = asked else { panic!() };
        assert!(dialog.text[0].contains("5 项"), "{:?}", dialog.text);
        page.answered_question(prompt, "");
        assert_eq!(names(&page), ["工作 ", "游戏 f"]);
        page.open_menu(Target::Group(1), 0.0, 0.0, ZH);
        page.answered_question(Prompt::GroupName, "玩");
        page.answered_question(Prompt::GroupRemove, "");
        page.answered_question(Prompt::GroupRemove, "");
        assert_eq!((names(&page), page.group()), (vec!["工作 ".to_string()], 0));
    }
}
