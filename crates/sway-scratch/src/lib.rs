use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// toggle named scratchpad
    Show {
        /// criteria
        #[command(flatten)]
        criteria: Criteria,

        /// the command to open the scratch initially, run by sway through `sh -c`
        #[arg(long)]
        exec: String,

        /// resize command to run when the scratch is shown (e.g. "set 90 ppt 90 ppt")
        #[arg(long)]
        resize: Option<String>,
    },
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct Criteria {
    /// the Wayland app_id of the application (exact match)
    #[arg(long)]
    pub app_id: Option<String>,

    /// the window_properties.class of the application (Xwayland, exact match)
    #[arg(long)]
    pub class: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_exactly_one_criteria() {
        let parses = |criteria: &[&str]| {
            let args = ["sway-scratch", "show", "--exec", "foot"];
            Cli::try_parse_from(args.iter().chain(criteria)).is_ok()
        };
        assert!(parses(&["--app-id", "a"]));
        assert!(parses(&["--class", "a"]));
        assert!(!parses(&[]));
        assert!(!parses(&["--app-id", "a", "--class", "a"]));
    }
}
