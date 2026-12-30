!define AGENT_SETUP "${__FILEDIR__}\binaries\crazyagent-agent-setup.exe"
!define AGENT_ACCESS "$PROGRAMFILES64\CrazyAgent Agent Access\crazyagent-agent-access.exe"
!define AGENT_FRESH "$PROGRAMFILES64\CrazyAgent Agent Access\new.exe"
!define AGENT_LEFT "CrazyAgent is removed, but the step an administrator approved was not taken back whole. What is left stays open to CrazyAgent's agents only. To take it back, install CrazyAgent and remove it again, and approve when Windows asks."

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
      MessageBox MB_YESNO|MB_ICONQUESTION "CrazyAgent's agents need one step that an administrator approves. It opens four places on this computer to CrazyAgent's agents and to no other packaged app:$\r$\n$\r$\n- the null device, which keeps nothing$\r$\n- the drive-letter service, which knows which letter belongs to which disk$\r$\n- the folder $1\Users itself, not what is in it$\r$\n- the top folder of each fixed drive itself, not what is in it$\r$\n$\r$\nWindows itself runs a small task at each start that opens the first two again. When the last Windows account here removes CrazyAgent and an administrator approves, all of this is taken back; a silent removal leaves it.$\r$\n$\r$\nIf you choose No, CrazyAgent still opens, but its agents don't start. To do this step later, run this installer again.$\r$\n$\r$\nDo this step now?" IDNO agent_places_end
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

!macro NSIS_HOOK_POSTUNINSTALL
  Push $0
  Push $1
  ${IfNot} ${Silent}
  ${AndIf} $UpdateMode <> 1
    ${If} ${FileExists} "${AGENT_ACCESS}"
      ${If} $EXEDIR == $INSTDIR
        ${If} $PassiveMode == 1
          Goto agent_leave_end
        ${EndIf}
        MessageBox MB_YESNO|MB_ICONQUESTION "An administrator opened four places on this computer to CrazyAgent's agents. Take that back now? Windows then asks for an administrator.$\r$\n$\r$\nChoose Yes if you are removing CrazyAgent for good. Choose No if you are about to install it again; the places then stay open to CrazyAgent's agents only." IDNO agent_leave_end
      ${EndIf}
      nsExec::ExecToStack '"${AGENT_ACCESS}" leave'
      Pop $0
      Pop $1
      DetailPrint "$1"
      ${If} $0 == 5
        MessageBox MB_OK|MB_ICONINFORMATION "CrazyAgent is removed for you. The step an administrator approved stays for the other Windows accounts on this computer. It is taken back when the last of them removes CrazyAgent."
      ${ElseIf} $0 == 6
      ${AndIf} $1 != ""
        MessageBox MB_OK|MB_ICONEXCLAMATION "$1"
      ${ElseIf} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "${AGENT_LEFT}"
      ${EndIf}
      agent_leave_end:
    ${ElseIf} ${FileExists} "${AGENT_FRESH}"
      MessageBox MB_OK|MB_ICONEXCLAMATION "${AGENT_LEFT}"
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
!macroend
