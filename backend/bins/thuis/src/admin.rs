use clap::Subcommand;
use thuis_db::{Database, PoolSettings};
use thuis_inventory::InventoryCommand;
use thuis_kernel::acting::{self, SYSTEM_USER_ID};
use thuis_kernel::config::{DbConfig, Env, HttpConfig, LogConfig, StorageConfig};
use thuis_kernel::files::{FileStore, FilesConfig};
use thuis_kernel::identity::invites::{self, Invitee, SpaceGrant};
use thuis_kernel::identity::{agents, app_sessions, qr};
use thuis_kernel::ids::Uuid;
use thuis_kernel::people::{self, NewUser};

use crate::error::CliError;
use crate::telemetry;

/// `thuis admin ...`.
#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Create a person with their personal space (they own it).
    CreateUser {
        /// Display name, 1-80 characters.
        #[arg(long)]
        name: String,
        /// Make them the household admin.
        #[arg(long)]
        admin: bool,
        /// Language: nl or en.
        #[arg(long, default_value = "nl")]
        locale: String,
    },
    /// Print a one-time sign-in link for the web console (15 minutes), for
    /// when the admin has no phone with Thuis.
    LoginLink {
        /// Whose console (default: the household admin).
        #[arg(long)]
        user: Option<Uuid>,
    },
    /// Make an invite (one use, 15 minutes) and print its link and QR code.
    /// Scan it with Thuis on an iPhone. `--user` signs in someone who exists
    /// (the admin's first phone, or a new one); `--name` brings in someone
    /// new.
    Invite {
        /// An existing person: the phone that scans the invite is signed in as them.
        #[arg(long, conflicts_with_all = ["name", "preset", "spaces"], required_unless_present = "name")]
        user: Option<Uuid>,
        /// Someone new: their name, 1-80 characters.
        #[arg(long)]
        name: Option<String>,
        /// Someone new: nl or en.
        #[arg(long, default_value = "nl")]
        locale: String,
        /// Someone new: their permission preset.
        #[arg(long)]
        preset: Option<Uuid>,
        /// Someone new: a shared space to join, `<id>` or `<id>:<viewer|editor|owner>`
        /// (repeat for more).
        #[arg(long = "space")]
        spaces: Vec<SpaceGrant>,
    },
    /// Make a credential for the print agent or thuis-backup and print its
    /// token, once.
    AgentToken {
        /// Shown in the session list: "Print agent", "thuis-backup".
        #[arg(long)]
        name: String,
        /// What it may do: printing.agent or system.backup_report (repeat for
        /// more).
        #[arg(long = "scope", required = true)]
        scopes: Vec<String>,
        /// Whose credential (default: the household admin).
        #[arg(long)]
        user: Option<Uuid>,
    },
    /// Make an app session for a person, as signing in on the iPhone does
    /// (`POST /api/v1/auth/invite`), and print only its token, once. For the
    /// app's development loop and support: the person must be active.
    AppSession {
        /// Whose session.
        #[arg(long)]
        user: Uuid,
        /// Shown in their session list ("Dev iPhone"), at most 80 characters.
        #[arg(long)]
        device_name: Option<String>,
    },
    /// The inventory: import today's household server or a phone backup.
    #[command(subcommand)]
    Inventory(InventoryCommand),
}

/// Runs an admin command against THUIS_DATABASE_URL (system context).
pub async fn run(command: AdminCommand) -> Result<(), CliError> {
    telemetry::init(&LogConfig::load(&Env)?)?;
    let config = DbConfig::load(&Env)?;
    let db = Database::connect(
        config.url.expose(),
        &PoolSettings {
            max_connections: 1,
            application_name: "thuis-admin",
            ..PoolSettings::default()
        },
    )
    .await?;
    match command {
        AdminCommand::CreateUser {
            name,
            admin,
            locale,
        } => {
            let mut tx = db.system().begin().await?;
            let created = people::create_user(
                &mut tx,
                &NewUser {
                    display_name: &name,
                    is_admin: admin,
                    locale: &locale,
                },
            )
            .await?;
            tx.commit().await?;
            println!("user:           {}", created.user_id);
            println!("personal space: {}", created.personal_space_id);
            if admin {
                println!("role:           household admin");
            }
        }
        AdminCommand::LoginLink { user } => {
            let origin = HttpConfig::load(&Env)?.origin();
            let mut tx = db.system().begin().await?;
            let link = invites::create_login_link(&mut tx, &origin, user).await?;
            tx.commit().await?;
            println!("for:     {} ({})", link.display_name, link.user_id);
            println!("expires: {}", link.expires_at.to_rfc3339());
            println!("open it once, in the browser you want to sign in with:");
            println!("{}", link.url);
        }
        AdminCommand::Invite {
            user,
            name,
            locale,
            preset,
            spaces,
        } => {
            let origin = HttpConfig::load(&Env)?.origin();
            let invitee = match (user, name.as_deref()) {
                (Some(user_id), _) => Invitee::Existing { user_id },
                (None, Some(display_name)) => Invitee::NewPerson {
                    display_name,
                    locale: &locale,
                    preset_id: preset,
                    spaces: &spaces,
                },
                (None, None) => {
                    return Err(thuis_kernel::Error::invalid("give --user or --name").into());
                }
            };
            let mut tx = db.system().begin().await?;
            let invite = invites::create(&mut tx, &origin, SYSTEM_USER_ID, &invitee).await?;
            tx.commit().await?;
            println!("person:  {}", invite.user_id);
            println!("expires: {}", invite.expires_at.to_rfc3339());
            println!("scan the QR code with the iPhone camera, or open the link:");
            println!("{}", invite.url);
            println!("{}", qr::terminal(&invite.url)?);
        }
        AdminCommand::AgentToken { name, scopes, user } => {
            let scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
            let mut tx = db.system().begin().await?;
            let agent = agents::create(
                &mut tx,
                &agents::NewAgent {
                    name: &name,
                    scopes: &scopes,
                    user_id: user,
                },
            )
            .await?;
            tx.commit().await?;
            println!("session: {}", agent.session.id);
            println!("owner:   {}", agent.user_id);
            println!("token (shown once; revoke with DELETE /api/v1/sessions/<session>):");
            println!("{}", agent.session.token.expose());
        }
        AdminCommand::AppSession { user, device_name } => {
            let mut tx = db.system().begin().await?;
            let minted = app_sessions::mint(
                &mut tx,
                &app_sessions::NewAppSession {
                    user_id: user,
                    device_name: device_name.as_deref(),
                },
            )
            .await?;
            tx.commit().await?;
            // Only the token on stdout, so `$(thuis admin app-session ..)`
            // captures it; the rest is for the person at the terminal.
            eprintln!(
                "app session {} for {} ({}); revoke with DELETE /api/v1/sessions/{}",
                minted.session.id, minted.display_name, minted.user_id, minted.session.id
            );
            println!("{}", minted.session.token.expose());
        }
        AdminCommand::Inventory(command) => {
            let storage = StorageConfig::load(&Env)?;
            let files = FilesConfig::load(&Env)?;
            let store = FileStore::new(storage.files_dir, files.max_bytes);
            let output =
                thuis_inventory::cli::run(command, &db.scoped(acting::system()), &store).await?;
            print!("{output}");
            if !output.ends_with('\n') {
                println!();
            }
        }
    }
    db.close().await;
    Ok(())
}
