use crate::entry::HistoryEntry;
use crate::errors;
use crate::utils::{encode_metafied, read_history_file};
use chrono::{Local, NaiveDate};
use expand_tilde::expand_tilde;
use std::collections::HashMap;
use std::fs;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Suffix to append to the backup files before the local timestamp
pub const BACKUP_FILE_SUFFIX: &str = ".zhc_backup_";
/// Timestamp format for the backup files
const BACKUP_FILE_TIMESTAMP_FORMAT: &str = "%Y-%m-%d-%Hh%Mm%Ss%3fms";

pub struct History {
    /// The filename where the history was read
    filename: String,

    /// The history entries
    entries: Vec<HistoryEntry>,
}

impl History {
    /// Reads a Zsh history file and populates a `History` struct
    pub fn from_file<P: AsRef<Path>>(filepath: &P) -> Result<Self, errors::HistoryError> {
        let expanded_path =
            expand_tilde(filepath).expect("Failed to expand tilde in the file path");

        let commands = read_history_file(&expanded_path)?;

        let entries = commands
            .into_iter()
            .filter_map(|line| HistoryEntry::try_from(line).ok())
            .collect::<Vec<HistoryEntry>>();

        Ok(History {
            filename: expanded_path.to_string_lossy().to_string(),
            entries,
        })
    }

    /// Write the history to the filesystem and optionally take a backup.
    /// Returns the path to the backup file if a backup was taken.
    /// Otherwise, returns `None`.
    pub fn write(&self, backup: bool) -> Result<Option<String>, errors::HistoryError> {
        let backup_path = if backup {
            let now = Local::now()
                .format(BACKUP_FILE_TIMESTAMP_FORMAT)
                .to_string();
            let backup_path = format!("{}{}{}", self.filename, BACKUP_FILE_SUFFIX, now);

            println!("Backing up the history to '{backup_path}'");
            fs::copy(&self.filename, backup_path.clone()).map_err(|e| {
                errors::HistoryError::BackUpError(backup_path.clone(), e.to_string())
            })?;

            Some(backup_path)
        } else {
            None
        };

        let output_file = File::create(&self.filename)
            .map_err(|e| errors::HistoryError::FileIoError(self.filename.clone(), e.to_string()))?;

        let mut writer = BufWriter::new(output_file);

        for entry in &self.entries {
            let line = format!("{}\n", entry.to_history_line());
            writer.write_all(&encode_metafied(line.as_bytes())).unwrap();
        }
        writer.flush().unwrap();

        Ok(backup_path)
    }

    /// Count the number of duplicate commands in the history.
    pub fn duplicate_commands_count(&self) -> usize {
        let mut command_counts: HashMap<&str, usize> = HashMap::new();

        for entry in &self.entries {
            *command_counts.entry(entry.command()).or_insert(0) += 1;
        }

        command_counts.values().filter(|&count| *count > 1).count()
    }

    /// Remove the duplicate commands from the history.
    /// This function retains the last occurrence of a command when duplicates are found.
    /// Returns the number of removed duplicate commands.
    pub fn remove_duplicates(&mut self) -> usize {
        let before_count = self.entries.len();
        let mut command_to_last_index: HashMap<&str, usize> = HashMap::new();

        // Single pass to find last occurrence of each command
        for (index, entry) in self.entries.iter().enumerate() {
            command_to_last_index.insert(entry.command(), index);
        }

        // Create new vector with only the entries at their last occurrence
        let mut new_entries = Vec::with_capacity(command_to_last_index.len());
        for (index, entry) in self.entries.iter().enumerate() {
            if command_to_last_index[entry.command()] == index {
                new_entries.push(entry.clone());
            }
        }

        // Replace the entries with the deduplicated vector
        self.entries = new_entries;

        before_count - self.entries.len()
    }

    /// Remove commands between two dates (inclusive).
    pub fn remove_between_dates(&mut self, start: &NaiveDate, end: &NaiveDate) -> usize {
        let before_count = self.entries.len();

        self.entries.retain(|entry| {
            entry
                .timestamp_as_date_time()
                .map(|dt| {
                    let date = dt.date_naive();
                    !(date >= *start && date <= *end)
                })
                .unwrap_or(true) // Keep entries with invalid timestamps
        });

        let removed_count = before_count - self.entries.len();

        println!(
            "{} commands removed between {} and {}.",
            removed_count,
            start.format("%Y-%m-%d"),
            end.format("%Y-%m-%d"),
        );

        removed_count
    }

    /// Returns the number of entries in the history
    pub fn size(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if the history is empty
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the filename where the history was read
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Returns a read-only slice of the history entries
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use pretty_assertions::assert_eq;
    use std::thread::sleep;
    use std::time::Duration;
    use test_helpers::{get_tmp_file, get_tmp_file_with_invalid_utf8};

    #[test]
    fn test_empty_history() {
        assert_eq!(History::from_file(&get_tmp_file("")).unwrap().size(), 0);
    }

    #[test]
    fn test_from_file() {
        let cmds = [
            ": 1732577005:0;tf fmt -recursive",
            ": 1732577037:0;tf apply",
        ];

        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let history = History::from_file(&tmp_hist_file).unwrap();

        assert_eq!(history.entries.len(), 2, "Wrong number of history entries!");

        assert_eq!(history.entries[0].command(), "tf fmt -recursive");
        assert_eq!(*history.entries[0].duration(), Duration::from_secs(0));
        assert_eq!(*history.entries[0].timestamp(), 1732577005);

        assert_eq!(history.entries[1].command(), "tf apply");
        assert_eq!(*history.entries[1].duration(), Duration::from_secs(0));
        assert_eq!(*history.entries[1].timestamp(), 1732577037);
    }

    #[test]
    fn test_from_file_multiline_commands() {
        let cmds = [
            r#": 1733015058:0;echo 'hello hacha \
world'"#,
            r#": 1732659779:0;echo 'multiple \
line'"#,
            r#": 1732659789:0;reload"#,
        ];
        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let history = History::from_file(&tmp_hist_file).unwrap();

        assert_eq!(history.entries.len(), 3, "Wrong number of history entries!");

        // First command
        assert_eq!(
            history.entries[0].command(),
            r#"echo 'hello hacha \
world'"#
        );

        // Second command
        assert_eq!(
            history.entries[1].command(),
            r#"echo 'multiple \
line'"#
        );

        // Third command
        assert_eq!(history.entries[2].command(), "reload");
    }

    #[test]
    fn test_non_utf_8_chars_in_the_fle() {
        // Create a temporary file with non-UTF-8 content using test_helpers
        let tmpfile = get_tmp_file_with_invalid_utf8();

        // Try to read the history file - this should fail with LineEncodingError
        let result = History::from_file(&tmpfile);

        let error = result.err().expect("Expected an error when reading non-UTF-8 content");
        match error {
            errors::HistoryError::LineEncodingError(line_number, error_msg) => {
                assert_eq!(line_number, "2", "Error should occur on line 2");
                assert!(
                    error_msg.contains("invalid utf-8"),
                    "Error message should mention UTF-8: {}",
                    error_msg
                );
            }
            other => panic!("Expected LineEncodingError but got: {:?}", other),
        }
    }

    /// Commands with non-ASCII characters: (description, command, command as stored by Zsh).
    /// The expected bytes come from history files written by Zsh itself.
    const SPECIAL_CHARS_COMMANDS: &[(&str, &str, &[u8])] = &[
        (
            "Cyrillic",
            "echo 'Съешь ещё этих мягких французских булок, Ёжик'",
            b"echo '\xD0\x83\x81\xD1\x83\xAA\xD0\xB5\xD1\x83\xA8\xD1\x83\xAC \xD0\xB5\xD1\
                \x83\xA9\xD1\x83\xB1 \xD1\x83\xAD\xD1\x82\xD0\xB8\xD1\x83\xA5 \xD0\xBC\xD1\
                \x83\xAF\xD0\xB3\xD0\xBA\xD0\xB8\xD1\x83\xA5 \xD1\x83\xA4\xD1\x80\xD0\xB0\
                \xD0\xBD\xD1\x83\xA6\xD1\x83\xA3\xD0\xB7\xD1\x81\xD0\xBA\xD0\xB8\xD1\x83\
                \xA5 \xD0\xB1\xD1\x83\xA3\xD0\xBB\xD0\xBE\xD0\xBA, \xD0\x81\xD0\xB6\xD0\xB8\
                \xD0\xBA'",
        ),
        (
            "special characters",
            "echo \"¡ñandú! àéîõü ß € £ § © ± № « » — … “quotes” ？！\"",
            b"echo \"\xC2\x83\x81\xC3\xB1and\xC3\xBA! \xC3\x83\x80\xC3\xA9\xC3\xAE\xC3\xB5\
                \xC3\xBC \xC3\x83\xBF \xE2\x82\xAC \xC2\xA3 \xC2\xA7 \xC2\xA9 \xC2\xB1 \xE2\
                \x83\xA4\x83\xB6 \xC2\xAB \xC2\xBB \xE2\x80\x83\xB4 \xE2\x80\xA6 \xE2\x80\
                \x83\xBCquotes\xE2\x80\x83\xBD \xEF\xBC\x83\xBF\xEF\xBC\x81\"",
        ),
        (
            "Chinese",
            "echo '文字 历史记录 清理 漢字 测试'",
            b"echo '\xE6\x83\xB6\x83\xA7\xE5\xAD\x83\xB7 \xE5\x83\xAE\x83\xA6\xE5\x83\xAF\
                \xB2\xE8\xAE\xB0\xE5\xBD\x83\xB5 \xE6\xB8\x83\xA5\xE7\x83\xB0\x83\xA6 \xE6\
                \xBC\x83\x82\xE5\xAD\x83\xB7 \xE6\xB5\x83\xAB\xE8\xAF\x83\xB5'",
        ),
        (
            "Japanese and Korean",
            "echo 'ヒストリー ッ 한국어'",
            b"echo '\xE3\x83\xA3\x83\xB2\xE3\x82\xB9\xE3\x83\xA3\x83\xA8\xE3\x83\xA3\xAA\
                \xE3\x83\xA3\xBC \xE3\x83\xA3\x83\xA3 \xED\x83\xB5\x83\xBC\xEA\xB5\xAD\xEC\
                \x83\xB6\xB4'",
        ),
        (
            "emoji (with modifiers and ZWJ)",
            "echo '🎉 🔥 👍🏽 👨‍👩‍👧‍👦 🇺🇦 ❤️'",
            b"echo '\xF0\x83\xBF\x83\xAE\x83\xA9 \xF0\x83\xBF\x83\xB4\xA5 \xF0\x83\xBF\x83\
                \xB1\x83\xAD\xF0\x83\xBF\x83\xAF\xBD \xF0\x83\xBF\x83\xB1\xA8\xE2\x80\x83\
                \xAD\xF0\x83\xBF\x83\xB1\xA9\xE2\x80\x83\xAD\xF0\x83\xBF\x83\xB1\xA7\xE2\x80\
                \x83\xAD\xF0\x83\xBF\x83\xB1\xA6 \xF0\x83\xBF\x83\xA7\xBA\xF0\x83\xBF\x83\
                \xA7\xA6 \xE2\x83\xBD\xA4\xEF\xB8\x83\xAF'",
        ),
        (
            "everything mixed",
            "git commit -m 'Привет, 世界! 🎉 ~`#$%^&*()[]{}|;<>?'",
            b"git commit -m '\xD0\x83\xBF\xD1\x80\xD0\xB8\xD0\xB2\xD0\xB5\xD1\x82, \xE4\
                \xB8\x83\xB6\xE7\x83\xB5\x83\xAC! \xF0\x83\xBF\x83\xAE\x83\
                \xA9 ~`#$%^&*()[]{}|;<>?'",
        ),
    ];

    /// Reading and writing must preserve any character and produce the encoding used by Zsh,
    /// including when the file was previously written as plain UTF-8.
    #[test]
    fn test_special_chars_round_trip() {
        // Every command is present twice, so that removing the duplicates is covered too
        let to_file_content = |commands: Vec<&[u8]>, times: usize| -> Vec<u8> {
            let lines: Vec<u8> = commands
                .iter()
                .flat_map(|command| [b": 1732577005:0;", *command, b"\n"].concat())
                .collect();
            lines.repeat(times)
        };
        let plain: Vec<&[u8]> = SPECIAL_CHARS_COMMANDS
            .iter()
            .map(|(_, command, _)| command.as_bytes())
            .collect();
        let metafied: Vec<&[u8]> = SPECIAL_CHARS_COMMANDS
            .iter()
            .map(|(_, _, metafied)| *metafied)
            .collect();
        let expected_content = to_file_content(metafied.clone(), 1);

        for (encoding, commands) in [("metafied", metafied), ("plain UTF-8", plain)] {
            let tmp_hist_file = get_tmp_file("");
            fs::write(&tmp_hist_file, to_file_content(commands, 2)).unwrap();

            let mut history = History::from_file(&tmp_hist_file).unwrap();
            assert_eq!(history.remove_duplicates(), SPECIAL_CHARS_COMMANDS.len());
            history.write(false).unwrap();
            assert_eq!(
                fs::read(&tmp_hist_file).unwrap(),
                expected_content,
                "Wrong content written from a {encoding} file"
            );

            // The written file should be readable again, with the same commands
            let history = History::from_file(&tmp_hist_file).unwrap();
            assert_eq!(history.size(), SPECIAL_CHARS_COMMANDS.len());
            for (entry, (name, command, _)) in history.entries().iter().zip(SPECIAL_CHARS_COMMANDS)
            {
                assert_eq!(entry.command(), *command, "{name} from a {encoding} file");
            }
        }
    }

    // Remove duplicate commands from the history
    #[test]
    fn test_remove_duplicates() {
        let cmds = [
            ": 1732577005:0;tf fmt -recursive",
            ": 1732577037:0;tf apply",
            ": 1732577157:0;tf apply",
            ": 1732577197:0;echo 'hello world'",
        ];

        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let mut history = History::from_file(&tmp_hist_file).unwrap();

        assert_eq!(history.entries.len(), 4);
        let count = history.remove_duplicates();
        assert_eq!(count, 1, "One duplicate command should have been removed");
        assert_eq!(history.entries.len(), 3, "Wrong number of history entries!");
        assert_eq!(history.entries[0].command(), "tf fmt -recursive");

        assert_eq!(history.entries[1].command(), "tf apply");
        assert_eq!(*history.entries[1].timestamp(), 1732577157);

        assert_eq!(history.entries[2].command(), "echo 'hello world'");
    }

    #[test]
    fn test_duplicate_commands_count() {
        let cmds = [
            ": 1732577005:0;tf fmt -recursive",
            ": 1732577037:0;tf apply",
            ": 1732577157:0;tf apply",
            ": 1732577197:0;echo 'hello world'",
            ": 1732577200:0;echo 'hello world'",
        ];
        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let history = History::from_file(&tmp_hist_file).unwrap();
        let duplicate_count = history.duplicate_commands_count();
        assert_eq!(duplicate_count, 2, "There should be 2 duplicate commands");
    }

    // Write the history to a file with a backup
    #[test]
    fn test_write_with_a_backup() {
        // Create a history with some entries
        let cmds = [
            ": 1732577005:0;tf fmt -recursive",
            ": 1732577037:0;tf apply",
            ": 1732577157:0;echo 'hello world'",
        ];

        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let hist_file_modified_before = fs::metadata(&tmp_hist_file).unwrap().modified().unwrap();
        let history = History::from_file(&tmp_hist_file).unwrap();

        // The precision of SystemTime can depend on the underlying OS-specific time format.
        // So we add a few milliseconds of sleep to ensure the modified time is different.
        sleep(Duration::from_millis(500));

        // Write with backup enabled
        let backup_path = history
            .write(true)
            .expect("Could not write history to temporary backup");

        let backup_path = backup_path.expect("Expected Some backup path, got None");

        // Backup file should exist
        assert!(Path::new(&backup_path).exists(), "Backup file should exist");

        // Backup file should contain the original content
        let backup_content = fs::read_to_string(&backup_path).expect("Failed to read backup file");
        let expected_content = format!("{}\n", cmds.join("\n"));
        assert_eq!(
            backup_content, expected_content,
            "Backup file content mismatch"
        );

        // Original file should still exist and contain the history entries
        let original_content =
            fs::read_to_string(tmp_hist_file.path()).expect("Failed to read original file");
        assert_eq!(
            original_content, expected_content,
            "Original file content mismatch"
        );

        // Check if the has been modified
        let hist_file_modified_after = fs::metadata(&tmp_hist_file).unwrap().modified().unwrap();
        assert!(
            hist_file_modified_after > hist_file_modified_before,
            "History file should have been modified. Before: {:?}, After: {:?}",
            hist_file_modified_before,
            hist_file_modified_after
        );

        // Clean up the backup file
        fs::remove_file(&backup_path).unwrap();
    }

    // Write the history to a file without a backup
    #[test]
    fn test_write_with_no_backup() {
        // Create a history with some entries
        let cmds = [
            ": 1732577005:0;tf fmt -recursive",
            ": 1732577037:0;tf apply",
            ": 1732577157:0;echo 'hello world'",
        ];

        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let hist_file_modified_before = fs::metadata(&tmp_hist_file).unwrap().modified().unwrap();
        let history = History::from_file(&tmp_hist_file).unwrap();

        // The precision of SystemTime can depend on the underlying OS-specific time format.
        // So we add a few milliseconds of sleep to ensure the modified time is different.
        sleep(Duration::from_millis(500));

        // Write with backup disabled
        let backup_path = history
            .write(false)
            .expect("Could not write history to temporary backup");
        assert_eq!(backup_path, None, "Expected no backup path");

        // Original file should still exist and contain the history entries
        let expected_content = format!("{}\n", cmds.join("\n"));
        let original_content =
            fs::read_to_string(tmp_hist_file.path()).expect("Failed to read original file");
        assert_eq!(
            original_content, expected_content,
            "Original file content mismatch"
        );

        // Check if the has been modified
        let hist_file_modified_after = fs::metadata(&tmp_hist_file).unwrap().modified().unwrap();
        assert!(
            hist_file_modified_after > hist_file_modified_before,
            "History file should have been modified. Before: {:?}, After: {:?}",
            hist_file_modified_before,
            hist_file_modified_after
        );

        // No backup file should have been created - we can't easily test this without knowing
        // the exact timestamp format, but we've verified that backup_path is None
    }

    // Remove commands between two dates
    #[test]
    fn test_remove_between_dates() {
        let cmds = [
            format!(
                ": {}:0;echo 'first command'",
                Local
                    .with_ymd_and_hms(2020, 1, 1, 12, 0, 0)
                    .unwrap()
                    .timestamp()
            ),
            format!(
                ": {}:0;echo 'second command'",
                Local
                    .with_ymd_and_hms(2024, 2, 1, 12, 0, 0)
                    .unwrap()
                    .timestamp()
            ),
            format!(
                ": {}:0;echo 'third command'",
                Local
                    .with_ymd_and_hms(2025, 3, 3, 12, 0, 0)
                    .unwrap()
                    .timestamp()
            ),
            format!(
                ": {}:0;echo 'fourth command'",
                Local
                    .with_ymd_and_hms(2026, 4, 3, 12, 0, 0)
                    .unwrap()
                    .timestamp()
            ),
            format!(
                ": {}:0;echo 'fifth command'",
                Local
                    .with_ymd_and_hms(2027, 4, 3, 12, 0, 0)
                    .unwrap()
                    .timestamp()
            ),
        ];

        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let mut history = History::from_file(&tmp_hist_file).unwrap();

        let remove_count = history.remove_between_dates(
            &NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            &NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(),
        );

        assert_eq!(remove_count, 2, "We should have removed 2 entries");

        assert_eq!(
            history.entries.len(),
            3,
            "We should have 2 entries left after removal"
        );
        assert_eq!(history.entries[0].command(), "echo 'first command'");
        assert_eq!(history.entries[1].command(), "echo 'fourth command'");

        // Remove with a date range that matches no entries
        let removed_count = history.remove_between_dates(
            &NaiveDate::from_ymd_opt(2030, 1, 1).unwrap(),
            &NaiveDate::from_ymd_opt(2030, 12, 31).unwrap(),
        );
        assert_eq!(removed_count, 0, "No entries should have been removed");
        assert_eq!(history.entries.len(), 3, "We should still have 3 entries");
    }

    /// Test the date_range function makes sure it correctly identifies the min and max dates
    #[test]
    fn test_date_range() {
        use crate::analyze::HistoryAnalyzer;

        // Common case with multiple entries
        let cmds = [
            ": 1707258478:0;echo 'first command'",
            ": 1766959482:0;echo 'second command'",
        ];
        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let history = History::from_file(&tmp_hist_file).unwrap();
        let analyzer = HistoryAnalyzer::new(&history);
        let date_range = analyzer.date_range().unwrap();
        assert_eq!(date_range.0, NaiveDate::from_ymd_opt(2024, 2, 6).unwrap());
        assert_eq!(date_range.1, NaiveDate::from_ymd_opt(2025, 12, 28).unwrap());

        // Empty history
        let cmds: [&str; 0] = [];
        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let empty_history = History::from_file(&tmp_hist_file).unwrap();
        let empty_analyzer = HistoryAnalyzer::new(&empty_history);
        assert!(empty_analyzer.date_range().is_none());

        // Reverse order entries
        let cmds = [
            ": 1766959482:0;echo 'second command'",
            ": 1707258478:0;echo 'first command'",
        ];
        let tmp_hist_file = get_tmp_file(cmds.join("\n").as_str());
        let history = History::from_file(&tmp_hist_file).unwrap();
        let analyzer = HistoryAnalyzer::new(&history);
        let date_range = analyzer.date_range().unwrap();
        assert_eq!(date_range.0, NaiveDate::from_ymd_opt(2024, 2, 6).unwrap());
        assert_eq!(date_range.1, NaiveDate::from_ymd_opt(2025, 12, 28).unwrap());
    }
}
