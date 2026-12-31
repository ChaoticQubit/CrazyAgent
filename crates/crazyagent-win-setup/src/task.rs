/// The start-up task's name, at the top of the task list, where only an administrator can put
/// a task in the place of another account's.
pub const NAME: &str = "CrazyAgent agent access";

/// The start-up task as Windows reads it: at each start, on battery too, Windows itself runs the
/// lasting program with one fixed word. Only SYSTEM and administrators may change the task.
/// Input: the program's full path. Output: the task's text.
pub fn xml(program: &str) -> String {
    let program = escaped(program);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Lets CrazyAgent's agents use the null device and the drive-letter service after a restart. Removing CrazyAgent removes this task.</Description>
    <SecurityDescriptor>O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;BU)</SecurityDescriptor>
  </RegistrationInfo>
  <Triggers>
    <BootTrigger>
      <Enabled>true</Enabled>
    </BootTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT5M</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{program}"</Command>
      <Arguments>devices</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The task's text as the file Windows' task tool reads: UTF-16 with its mark. Input: the
/// text. Output: the bytes.
pub fn file(xml: &str) -> Vec<u8> {
    std::iter::once(0xFEFF)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_runs_only_the_lasting_program_with_one_fixed_word_as_windows_itself() {
        let text = xml(r"C:\Program Files\R&D\access.exe");
        assert_eq!(text.matches("<Exec>").count(), 1);
        assert!(text.contains(
            "<Command>\"C:\\Program Files\\R&amp;D\\access.exe\"</Command>\n      <Arguments>devices</Arguments>"
        ));
        assert!(text.contains("<UserId>S-1-5-18</UserId>"));
        assert_eq!(text.matches("<BootTrigger>").count(), 1);
    }

    #[test]
    fn the_task_also_runs_on_battery() {
        let text = xml("a.exe");
        assert!(text.contains("<DisallowStartIfOnBatteries>false<"));
        assert!(text.contains("<StopIfGoingOnBatteries>false<"));
    }

    #[test]
    fn the_file_carries_the_mark_its_first_line_promises() {
        let bytes = file("<?xml");
        assert_eq!(bytes[..4], [0xFF, 0xFE, b'<', 0]);
        assert_eq!(bytes.len(), 12);
    }
}
