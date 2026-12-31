//! The screens of DESIGN.md §10, one module per screen, grouped as the board groups them:
//!
//! | group | screens |
//! |---|---|
//! | [`entry`] | S01 login (and «Свой сервер», the invite entry), S02/S02b access, S03 AI consent, S04 Telegram key |
//! | [`onboarding`] | S05–S07 photos, S08 Health, S09 notifications, S10–S12 targets |
//! | [`inbox`] | S13–S15 «Нашлось», S16 draft and correction |
//! | [`today`] | S17/S18 «Сегодня» |
//! | [`capture`] | S19 add sheet and its text sheet, S20 voice sheet; the time and split sheets of S16 / S21 |
//! | [`meal`] | S21 meal, S22 grams |
//! | [`history`] | S23 history, S24 a past day |
//! | [`charts`] | S25/S26 «Графики» |
//! | [`bank`] | S27 «Банк», S28 workout sheet |
//! | [`receipts`] | S29 receipts, S30 receipt and its line sheet |
//! | [`water`] | S31 «Вода» |
//! | [`recipe`] | S41 «Что приготовить» (the bot's 🍳 Рецепт) |
//! | [`settings`] | S32 settings, S33 reminders, S34 account deletion |
//! | [`admin`] | S35 people (and the invites of a server in local mode), S36 announcement |
//! | [`feedback`] | S46 «Сообщить о проблеме», S46b its question after a shake, S47/S47b the reports, S48 the tour |
//! | [`system`] | S37–S39 notification previews, S40 splash |
//!
//! A screen is a gpui view: `pub struct XScreen` with `new(env, window, cx)`, rendering what fills the space
//! between the status bar and the dock / tab bar; a screen with a dock also has `pub fn dock(..)`. The shell
//! builds them through [`build`], [`build_sheet`] and [`dock`].

pub mod admin;
pub mod bank;
pub mod capture;
pub mod charts;
pub mod entry;
pub mod feedback;
pub mod history;
pub mod inbox;
pub mod meal;
pub mod onboarding;
pub mod receipts;
pub mod recipe;
pub mod settings;
pub mod system;
pub mod today;
pub mod water;

mod scaffold;

use gpui::{AnyElement, AnyView, App, AppContext as _, Window};

pub use scaffold::{Pending, PendingSheet};

use crate::shell::{
    Env,
    routes::{Route, Sheet, SheetTarget},
};

/// The view of `route`.
pub fn build(route: &Route, env: &Env, window: &mut Window, cx: &mut App) -> AnyView {
    let env = env.clone();
    match route {
        Route::Splash => cx
            .new(|cx| system::splash::SplashScreen::new(env, window, cx))
            .into(),
        Route::Login => cx
            .new(|cx| entry::login::LoginScreen::new(env, window, cx))
            .into(),
        Route::AccessPending => cx
            .new(|cx| entry::access::AccessScreen::new(env, false, window, cx))
            .into(),
        Route::AccessBlocked => cx
            .new(|cx| entry::access::AccessScreen::new(env, true, window, cx))
            .into(),
        Route::Consent => cx
            .new(|cx| entry::consent::ConsentScreen::new(env, window, cx))
            .into(),
        Route::Telegram { code } => cx
            .new(|cx| entry::telegram::TelegramScreen::new(env, code.clone(), window, cx))
            .into(),
        Route::PhotosAuto => cx
            .new(|cx| onboarding::photos::PhotosScreen::new(env, route.clone(), window, cx))
            .into(),
        Route::PhotosLimited { .. } | Route::PhotosShare => cx
            .new(|cx| onboarding::photos::PhotosScreen::new(env, route.clone(), window, cx))
            .into(),
        Route::Health => cx
            .new(|cx| onboarding::health::HealthScreen::new(env, window, cx))
            .into(),
        Route::NotificationsPrimer => cx
            .new(|cx| onboarding::notifications::NotificationsScreen::new(env, window, cx))
            .into(),
        Route::Targets(step) => cx
            .new(|cx| onboarding::targets::TargetsScreen::new(env, *step, window, cx))
            .into(),
        Route::Inbox => cx
            .new(|cx| inbox::inbox::InboxScreen::new(env, window, cx))
            .into(),
        Route::Draft { id } => cx
            .new(|cx| inbox::draft::DraftScreen::new(env, *id, window, cx))
            .into(),
        Route::Today => cx
            .new(|cx| today::today::TodayScreen::new(env, window, cx))
            .into(),
        Route::Meal { id } => cx
            .new(|cx| meal::meal::MealScreen::new(env, *id, window, cx))
            .into(),
        Route::History => cx
            .new(|cx| history::history::HistoryScreen::new(env, window, cx))
            .into(),
        Route::Day { date } => cx
            .new(|cx| history::day::DayScreen::new(env, *date, window, cx))
            .into(),
        Route::Charts => cx
            .new(|cx| charts::charts::ChartsScreen::new(env, window, cx))
            .into(),
        Route::Bank => cx
            .new(|cx| bank::bank::BankScreen::new(env, window, cx))
            .into(),
        Route::Receipts => cx
            .new(|cx| receipts::list::ReceiptsScreen::new(env, window, cx))
            .into(),
        Route::Receipt { id } => cx
            .new(|cx| receipts::receipt::ReceiptScreen::new(env, *id, window, cx))
            .into(),
        Route::Water => cx
            .new(|cx| water::water::WaterScreen::new(env, window, cx))
            .into(),
        Route::Recipe => cx
            .new(|cx| recipe::recipe::RecipeScreen::new(env, window, cx))
            .into(),
        Route::Containers => cx
            .new(|cx| water::list::ContainersScreen::new(env, window, cx))
            .into(),
        Route::Settings => cx
            .new(|cx| settings::settings::SettingsScreen::new(env, window, cx))
            .into(),
        Route::Reminders => cx
            .new(|cx| settings::reminders::RemindersScreen::new(env, window, cx))
            .into(),
        Route::DeleteAccount => cx
            .new(|cx| settings::delete::DeleteScreen::new(env, window, cx))
            .into(),
        Route::AdminUsers => cx
            .new(|cx| admin::users::UsersScreen::new(env, window, cx))
            .into(),
        Route::AdminAnnounce => cx
            .new(|cx| admin::announce::AnnounceScreen::new(env, window, cx))
            .into(),
        Route::AdminFeedback => cx
            .new(|cx| feedback::admin::FeedbackListScreen::new(env, window, cx))
            .into(),
        Route::AdminReport { id } => cx
            .new(|cx| feedback::admin::ReportScreen::new(env, *id, window, cx))
            .into(),
        Route::Tour => cx
            .new(|cx| feedback::tour::TourScreen::new(env, window, cx))
            .into(),
        Route::HealthSettings => cx
            .new(|cx| settings::health::HealthSettingsScreen::new(env, window, cx))
            .into(),
        Route::System(kind) => cx
            .new(|cx| system::notifications::NotificationsPreview::new(env, *kind, window, cx))
            .into(),
    }
}

/// The content of `sheet`.
pub fn build_sheet(sheet: &Sheet, env: &Env, window: &mut Window, cx: &mut App) -> AnyView {
    let env = env.clone();
    match sheet {
        Sheet::Add => cx
            .new(|cx| capture::add::AddSheet::new(env, window, cx))
            .into(),
        Sheet::Text => cx
            .new(|cx| capture::text::TextSheet::new(env, window, cx))
            .into(),
        Sheet::Voice => cx
            .new(|cx| capture::voice::VoiceSheet::new(env, window, cx))
            .into(),
        Sheet::Grams { meal, item } => {
            let of = meal::grams::GramsOf::Meal {
                meal: *meal,
                item: *item,
            };
            cx.new(|cx| meal::grams::GramsSheet::new(env, of, window, cx))
                .into()
        }
        Sheet::DraftGrams { draft, item } => {
            let of = meal::grams::GramsOf::Draft {
                draft: *draft,
                item: *item,
            };
            cx.new(|cx| meal::grams::GramsSheet::new(env, of, window, cx))
                .into()
        }
        Sheet::AddFood { target } => cx
            .new(|cx| meal::food::FoodSheet::new(env, *target, window, cx))
            .into(),
        Sheet::NewItem { target } => {
            let of = match target {
                SheetTarget::Meal(meal) => meal::grams::GramsOf::NewMeal { meal: *meal },
                SheetTarget::Draft(draft) => meal::grams::GramsOf::NewDraft { draft: *draft },
                // Not offered over the text sheet: an empty sheet says the line is gone.
                SheetTarget::Text => meal::grams::GramsOf::NewDraft { draft: 0 },
            };
            cx.new(|cx| meal::grams::GramsSheet::new(env, of, window, cx))
                .into()
        }
        Sheet::Rename { draft } => cx
            .new(|cx| inbox::sheets::RenameSheet::new(env, *draft, window, cx))
            .into(),
        Sheet::Detach { draft } => cx
            .new(|cx| inbox::sheets::DetachSheet::new(env, *draft, window, cx))
            .into(),
        Sheet::Container { target } => cx
            .new(|cx| water::editor::ContainerSheet::new(env, target.clone(), window, cx))
            .into(),
        Sheet::ContainerAmount { target } => cx
            .new(|cx| water::editor::ContainerAmountSheet::new(env, target.clone(), window, cx))
            .into(),
        Sheet::Split { target } => cx
            .new(|cx| capture::split::SplitSheet::new(env, *target, window, cx))
            .into(),
        Sheet::When { target } => cx
            .new(|cx| capture::when::WhenSheet::new(env, *target, window, cx))
            .into(),
        Sheet::ReceiptLine { receipt, line } => cx
            .new(|cx| receipts::line::LineSheet::new(env, *receipt, *line, window, cx))
            .into(),
        Sheet::Workout => cx
            .new(|cx| bank::workout::WorkoutSheet::new(env, window, cx))
            .into(),
        Sheet::BankHelp => cx
            .new(|cx| bank::bank::BankHelpSheet::new(env, window, cx))
            .into(),
        Sheet::WaterAmount => cx
            .new(|cx| water::water::WaterAmountSheet::new(env, window, cx))
            .into(),
        Sheet::Weight => cx
            .new(|cx| charts::weight::WeightSheet::new(env, window, cx))
            .into(),
        Sheet::ManualTargets => cx
            .new(|cx| onboarding::targets::ManualSheet::new(env, window, cx))
            .into(),
        Sheet::Timezone => cx
            .new(|cx| onboarding::targets::TimezoneSheet::new(env, window, cx))
            .into(),
        Sheet::AutoConfirm => cx
            .new(|cx| settings::settings::AutoConfirmSheet::new(env, window, cx))
            .into(),
        Sheet::UserAccess { id } => cx
            .new(|cx| admin::users::UserAccessSheet::new(env, *id, window, cx))
            .into(),
        Sheet::ReminderTime { target } => cx
            .new(|cx| settings::reminders::ReminderTimeSheet::new(env, *target, window, cx))
            .into(),
        Sheet::AddReminder => cx
            .new(|cx| settings::reminders::AddReminderSheet::new(env, window, cx))
            .into(),
        Sheet::Server => cx
            .new(|cx| entry::server::ServerSheet::new(env, window, cx))
            .into(),
        Sheet::Redeem => cx
            .new(|cx| entry::invite::RedeemSheet::new(env, window, cx))
            .into(),
        Sheet::CreateInvite | Sheet::NewLogin => cx
            .new(|cx| admin::invites::InviteSheet::new(env, window, cx))
            .into(),
        Sheet::Feedback => cx
            .new(|cx| feedback::sheet::FeedbackSheet::new(env, window, cx))
            .into(),
    }
}

/// The sticky band above the tab bar (or the home area), when the screen has one now: none has since «Записать все»
/// moved under the deck of «Нашлось».
pub fn dock(_: &Route, _: &Env, _: &mut Window, _: &mut App) -> Option<AnyElement> {
    None
}
