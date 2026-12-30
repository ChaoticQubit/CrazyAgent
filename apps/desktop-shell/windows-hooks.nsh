!define AGENT_SETUP "${__FILEDIR__}\binaries\crazyagent-agent-setup.exe"
!define AGENT_ACCESS "$PROGRAMFILES64\CrazyAgent Agent Access\crazyagent-agent-access.exe"

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  Push $1
  ${IfNot} ${Silent}
  ${AndIf} $PassiveMode <> 1
  ${AndIf} $UpdateMode <> 1
    InitPluginsDir
    File "/oname=$PLUGINSDIR\crazyagent-agent-setup.exe" "${AGENT_SETUP}"
    nsExec::ExecToLog '"$PLUGINSDIR\crazyagent-agent-setup.exe" needed'
    Pop $0
    ${If} $0 == 3
      StrCpy $1 $WINDIR 2
      MessageBox MB_YESNO|MB_ICONQUESTION "CrazyAgent's agents need one step that an administrator approves. It opens four places on this computer to CrazyAgent's agents and to no other packaged app:$\r$\n$\r$\n- the null device, which keeps nothing$\r$\n- the drive-letter service, which knows which letter belongs to which disk$\r$\n- the folder $1\Users itself, not what is in it$\r$\n- the top folder of each fixed drive itself, not what is in it$\r$\n$\r$\nA small task opens the first two again each time Windows starts. Removing CrazyAgent takes all of this back.$\r$\n$\r$\nIf you choose No, CrazyAgent still opens, but its agents don't start. To do this step later, run this installer again.$\r$\n$\r$\nDo this step now?" IDNO agent_places_end
      nsExec::ExecToLog '"$PLUGINSDIR\crazyagent-agent-setup.exe" offer'
      Pop $0
      ${If} $0 == 4
        MessageBox MB_OK|MB_ICONINFORMATION "The step was not approved, so nothing was opened. CrazyAgent still opens, but its agents don't start. To do this step later, run this installer again and choose Yes."
      ${ElseIf} $0 == 2
        MessageBox MB_OK|MB_ICONEXCLAMATION "Part of the step could not be done, so some agents may not start. The installer's details name what is missing. Run this installer again and choose Yes to repeat the step."
      ${ElseIf} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "The step could not be done, so CrazyAgent's agents don't start. The installer's details say why. Run this installer again and choose Yes to repeat the step."
      ${EndIf}
      agent_places_end:
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  ${IfNot} ${Silent}
  ${AndIf} $UpdateMode <> 1
  ${AndIf} $EXEDIR != $INSTDIR
  ${AndIf} ${FileExists} "${AGENT_ACCESS}"
    nsExec::ExecToLog '"${AGENT_ACCESS}" leave'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "CrazyAgent is removed, but the step an administrator approved was not taken back whole. What is left stays open to CrazyAgent's agents only. To take it back, install CrazyAgent and remove it again, and approve when Windows asks."
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend
