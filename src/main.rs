mod app;
mod errors;
mod finder;
mod migrations;
mod path;
mod query_tag;
mod tag;

use std::{fmt::Write, path::PathBuf, process::exit};

use clap::{CommandFactory, Parser, Subcommand, ValueEnum, ValueHint};
use clap_complete::{Shell, generate};
use itertools::Either;

use git_version::git_version;
const GIT_VERSION: &str = git_version!(args = ["--always", "--dirty"], fallback = "unknown");

use crate::{
    app::App,
    errors::ProgramError,
    finder::{FileScanner, find_db},
    path::resolve_path,
    query_tag::QueryTag,
    tag::Tag,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum TagSort {
    /// Sort alphabetically
    Name,
    /// Sort by the number of files using the tag
    Count,
    /// Sort by the number of tags this tag implies
    Implies,
    /// Sort by the number of tags this tag is implied by
    Implied,
}

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Prints the version of the program.
    Version,
    /// Generates shell completions and prints them to stdout.
    Completions {
        /// The shell to generate completions for.
        shell: Shell,
    },

    /// Prints the location of the database that will be used.
    Database,
    /// Creates a new local database.
    /// Does nothing if the database exists already.
    InitLocal,
    /// Prints the database stats, like the number of files, tags, etc.
    Stats,

    /// Creates a copy of the database.
    Backup,

    /// Creates a new tag.
    /// Does nothing if the tag already exists.
    Create {
        /// The name of the tag.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,
    },
    /// Removes a tag and every reference to it.
    /// This is a destructive action.
    Remove {
        /// The tag to remove.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,

        /// Skip the confirmation prompt.
        #[arg(short, long)]
        force: bool,
    },
    /// Changes the name of a tag.
    Rename {
        /// The tag to rename.
        #[arg(value_hint = ValueHint::Other)]
        old: Tag,
        /// The new name.
        #[arg(value_hint = ValueHint::Other)]
        new: Tag,

        /// Skip the confirmation prompt.
        #[arg(short, long)]
        force: bool,
    },
    /// Merges 2 tags.
    /// This is a destructive action.
    Merge {
        /// The tag to merge.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,
        /// The tag to merge into.
        #[arg(value_hint = ValueHint::Other)]
        into: Tag,
        /// Optionally a name under which the result should be saved.
        /// By default the name of the `into` tag is used.
        #[arg(value_hint = ValueHint::Other)]
        new: Option<Tag>,

        /// Skip the confirmation prompt.
        #[arg(short, long)]
        force: bool,
    },
    /// Lists all the tags.
    /// The order of the results from the stats flags is always `count`, `implies`, `implied`.
    Tags {
        /// A file whose tags to list.
        #[arg(value_hint = ValueHint::FilePath)]
        file: Option<PathBuf>,
        /// Print the total number of files using each tag.
        #[arg(short, long, conflicts_with = "file")]
        count: bool,
        /// Print the number of tags this tag implies.
        #[arg(short, long, conflicts_with = "file")]
        implies: bool,
        /// Print the number of tags this tag is implied by.
        #[arg(short = 'I', long, conflicts_with = "file")]
        implied: bool,
        /// Sort the output.
        #[arg(short, long, default_value = "name", conflicts_with = "file")]
        sort: TagSort,
        /// Reverse the sort order.
        #[arg(short, long, conflicts_with = "file")]
        reverse: bool,
    },
    /// Returns the tags that also appear on the entries with `tag`, along their counts.
    Associated {
        /// The tag.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,
        /// Prints up to this many results.
        #[arg(short, long)]
        limit: Option<u64>,
    },

    /// Creates a tag mapping.
    Alias {
        /// The alias.
        #[arg(value_hint = ValueHint::Other)]
        alias: Tag,
        /// The tag to map to.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,
    },
    /// Removes a tag mapping.
    Unalias {
        /// The alias to remove.
        #[arg(value_hint = ValueHint::Other)]
        alias: Tag,
    },
    /// Lists all the tag mappings.
    Aliases {
        /// The tag aliases of which to list.
        #[arg(value_hint = ValueHint::Other)]
        tag: Option<Tag>,
    },

    /// Creates a tag implications.
    Imply {
        /// Implying.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,
        /// Implied.
        #[arg(value_hint = ValueHint::Other)]
        implied: Tag,
    },
    /// Removes a tag implication.
    Unimply {
        /// Implying.
        #[arg(value_hint = ValueHint::Other)]
        tag: Tag,
        /// Implied.
        #[arg(value_hint = ValueHint::Other)]
        implied: Tag,
    },
    /// Lists all tag implications.
    Implications {
        /// Of which tag.
        #[arg(value_hint = ValueHint::Other)]
        tag: Option<Tag>,
    },

    /// Tags a file.
    Tag {
        /// File to tag.
        #[arg(value_hint = ValueHint::FilePath)]
        file: PathBuf,
        /// Tags to add.
        #[arg(value_hint = ValueHint::Other)]
        tags: Vec<Tag>,
    },
    /// Removes tags from a file.
    Untag {
        /// File to untag.
        #[arg(value_hint = ValueHint::FilePath)]
        file: PathBuf,
        /// Tags to remove.
        /// If no tags are provided, all tags are removed, and the file is removed from tracking.
        #[arg(value_hint = ValueHint::Other)]
        tags: Vec<Tag>,
    },
    /// Tags every file in a directory, works recursively.
    /// This is a dangerous action.
    DirTag {
        /// Directory to scan.
        #[arg(value_hint = ValueHint::DirPath)]
        dir: PathBuf,

        /// Tags to add.
        #[arg(value_hint = ValueHint::Other)]
        tags: Vec<Tag>,

        /// Skip the confirmation prompt.
        #[arg(short, long)]
        force: bool,
    },

    /// Queries the database.
    Query {
        /// Query tags.
        #[arg(value_hint = ValueHint::Other)]
        query_tags: Vec<QueryTag>,
    },
    /// Lists all the files in the current directory that are not in the database.
    /// Symlinks are ignored.
    Untagged,
}

fn confirm() -> bool {
    matches!(inquire::Confirm::new("Are you sure?").prompt(), Ok(true))
}

fn always_confirm() -> bool {
    true
}

#[allow(clippy::too_many_lines)]
fn run() -> Result<(), ProgramError> {
    let args = Cli::parse();

    // that split here is ugly, but otherwise that command could be blocked
    // if it is not possible to create a global database.
    if let Commands::Completions { shell } = &args.command {
        let mut cmd = Cli::command();
        let name = cmd.get_name().to_string();
        generate(*shell, &mut cmd, name, &mut std::io::stdout());
        return Ok(());
    }
    if matches!(args.command, Commands::InitLocal) {
        return App::new(&PathBuf::from("file-tag.sqlite")).map(|_| ());
    }
    if matches!(args.command, Commands::Version) {
        println!("ft {} ({GIT_VERSION})", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let location = find_db()?;

    match args.command {
        Commands::Database => {
            println!("{location}");
            return Ok(());
        }
        Commands::Backup => {
            if std::fs::exists(&location.path).is_ok_and(|a| a) {
                let time = chrono::Utc::now();

                let new = location.path.with_file_name(format!(
                    "{}-{}.sqlite",
                    location.path.file_stem().unwrap().to_string_lossy(),
                    time.to_rfc3339()
                ));

                match std::fs::copy(location.path, &new) {
                    Ok(_) => println!("Backup of the database created at {}", new.display()),
                    Err(_) => eprintln!("Failed to create a backup"),
                }
            } else {
                println!("No database exists yet to be backed up");
            }

            return Ok(());
        }
        _ => {}
    }

    let mut db = App::new(&location.path)?;
    match args.command {
        Commands::InitLocal
        | Commands::Database
        | Commands::Backup
        | Commands::Version
        | Commands::Completions { .. } => {
            unreachable!()
        }
        Commands::Create { tag } => {
            db.create_tag(&tag)?;
            println!("Created tag {tag}");
        }
        Commands::Remove { tag, force: yes } => {
            db.remove_tag(&tag, if yes { always_confirm } else { confirm })?;
            println!("Removed tag {tag}");
        }
        Commands::Rename {
            old: old_tag,
            new: new_tag,
            force: yes,
        } => {
            db.rename_tag(
                &old_tag,
                &new_tag,
                if yes { always_confirm } else { confirm },
            )?;
            println!("Renamed {old_tag} to {new_tag}");
        }
        Commands::Merge {
            into: tag_a,
            tag: tag_b,
            new: new_tag,
            force: yes,
        } => {
            db.merge_tags(
                &tag_a,
                &tag_b,
                new_tag.as_ref(),
                if yes { always_confirm } else { confirm },
            )?;
            println!(
                "merged {tag_a} with {tag_b} (saved under {})",
                new_tag.as_ref().unwrap_or(&tag_a)
            );
        }
        Commands::Tags {
            file,
            count,
            sort,
            reverse,
            implies,
            implied,
        } => {
            if let Some(file) = file {
                let file = resolve_path(file, location.root.as_deref())?;

                let mut tags = db.tags(Some(&file))?;

                tags.sort_unstable();

                let tags = if reverse {
                    Either::Left(tags.into_iter().rev())
                } else {
                    Either::Right(tags.into_iter())
                };

                for tag in tags {
                    println!("{tag}");
                }
            } else {
                let mut rows = db.tags_counted()?;

                match sort {
                    // The name is first in the tuple.
                    TagSort::Name => rows.sort_unstable(),
                    TagSort::Count => {
                        rows.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    }
                    TagSort::Implies => {
                        rows.sort_unstable_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
                    }
                    TagSort::Implied => {
                        rows.sort_unstable_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
                    }
                }

                let rows = if reverse {
                    Either::Left(rows.into_iter().rev())
                } else {
                    Either::Right(rows.into_iter())
                };

                for (tag, count_count, implies_count, implied_count) in rows {
                    let mut line = String::new();

                    if count {
                        let _ = write!(line, "{count_count}\t");
                    }
                    if implies {
                        let _ = write!(line, "{implies_count}\t");
                    }
                    if implied {
                        let _ = write!(line, "{implied_count}\t");
                    }

                    println!("{line}{tag}");
                }
            }
        }
        Commands::Tag { file, tags } => {
            // if the file does not exist it will print that too.
            if file.is_symlink() || !file.is_file() {
                eprintln!("only files can be tagged");
                return Ok(());
            }

            let (created, added) =
                db.tag_entry(&resolve_path(file, location.root.as_deref())?, &tags)?;
            println!("{created} tags created, {added} tags added");
        }
        Commands::Untag { file, tags } => {
            let removed = db.untag_entry(&resolve_path(file, location.root.as_deref())?, &tags)?;
            println!("{removed} tags removed");
        }
        Commands::Query { query_tags } => {
            let mut required = Vec::new();
            let mut forbidden = Vec::new();
            for tag in query_tags {
                match tag {
                    QueryTag::Required(tag) => required.push(tag),
                    QueryTag::Forbidden(tag) => forbidden.push(tag),
                }
            }

            let mut results = db.query(&required, &forbidden)?;
            results.sort_unstable();
            for file in results {
                println!("{}", location.recreate(&file).display());
            }
        }
        Commands::Untagged => {
            let fs = FileScanner::new(std::env::current_dir().expect("Failed to get cwd"));
            for file in fs {
                let file = resolve_path(file.clone(), location.root.as_deref())
                    .unwrap_or(file.to_string_lossy().into_owned());

                if !db.is_in_db(&file)? {
                    println!("{}", location.recreate(&file).display());
                }
            }
        }
        Commands::Stats => {
            let (entries, tags, aliases, implications) = db.stats()?;
            println!("number of entries: {entries}");
            println!("number of tags: {tags}");
            println!("number of aliases: {aliases}");
            println!("number of implications: {implications}");
        }
        Commands::DirTag {
            dir,
            tags,
            force: yes,
        } => {
            let fs = FileScanner::new(dir);
            db.tag_multiple(
                fs.into_iter()
                    .filter_map(|f| resolve_path(f, location.root.as_deref()).ok()),
                &tags,
                if yes { always_confirm } else { confirm },
            )?;
        }
        Commands::Associated { tag, limit } => {
            let associated = db.tag_associated(&tag, limit.and_then(|v| i64::try_from(v).ok()))?;
            for (tag, count) in associated {
                println!("{count}\t{tag}");
            }
        }
        Commands::Alias { tag, alias } => {
            db.create_alias(&tag, &alias)?;
            println!("Created alias {alias}");
        }
        Commands::Unalias { alias } => {
            db.remove_alias(&alias)?;
            println!("Removed alias {alias}");
        }
        Commands::Aliases { tag } => {
            let aliases = db.aliases(tag.as_ref())?;
            for (alias, tag) in aliases {
                println!("{alias}\t{tag}");
            }
        }
        Commands::Imply {
            tag: implying,
            implied,
        } => {
            db.create_implication(&implying, &implied)?;
            println!("Created implication {implying} -> {implied}");
        }
        Commands::Unimply {
            tag: implying,
            implied,
        } => {
            db.remove_implication(&implying, &implied)?;
            println!("Removed implication {implying} -> {implied}");
        }
        Commands::Implications { tag } => {
            let implications = db.implications(tag.as_ref())?;
            for (implying, implied) in implications {
                println!("{implying}\t{implied}");
            }
        }
    }
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        if let ProgramError::UserCanceled = err {
        } else {
            eprintln!("{err}");
            exit(1)
        }
    }
}
