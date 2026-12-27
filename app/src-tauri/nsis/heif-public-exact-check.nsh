; Optional public HEIF exact-byte gate, review-only. Not included by the
; installed/local/public installer templates until corresponding-source and
; release policy acceptance. Compare only already path/identity-checked
; ordinary files. Caller must stage immutable embedded expected bytes in its
; private plugins directory and call BEFORE any installed-file writes.
;
; Stack: existing pathname, expected pathname -> "1" exact / "0" refusal.
; Clobbers R0..R9 and 0..8; caller saves any needed registers. No file writes.
Function IPixlyHeifPublicExactFile
  Pop $R1
  Pop $R0
  StrCpy $R2 0
  StrCpy $R5 0
  StrCpy $R6 0
  StrCpy $7 -1
  StrCpy $8 -1
  ; Read-only, share-read, OPEN_EXISTING, OPEN_REPARSE_POINT.
  System::Call 'kernel32::CreateFileW(w "$R0", i 0x80000000, i 1, p 0, i 3, i 0x00200000, p 0) p .r7'
  StrCmp $7 -1 heif_exact_done
  System::Call 'kernel32::CreateFileW(w "$R1", i 0x80000000, i 1, p 0, i 3, i 0x00200000, p 0) p .r8'
  StrCmp $8 -1 heif_exact_done
  ; Validate exact ordinary files and single link count using held handles.
  System::Alloc 52
  Pop $R4
  StrCmp $R4 0 heif_exact_done
  System::Call 'kernel32::GetFileInformationByHandle(p r7, p R4) i .r3'
  StrCmp $3 0 heif_exact_info_fail
  System::Call '*$R4(i .r3,i,i,i,i,i,i,i,i .r4,i .r5,i .r6,i,i)'
  IntOp $3 $3 & 0x410
  StrCmp $3 0 +2
    Goto heif_exact_info_fail
  StrCmp $6 1 +2
    Goto heif_exact_info_fail
  StrCmp $4 0 +2
    Goto heif_exact_info_fail
  ; Current exact files are <=16MiB. Zero/oversized reject.
  IntCmpU $5 16777216 heif_exact_size_ok heif_exact_size_ok heif_exact_info_fail
heif_exact_size_ok:
  StrCmp $5 0 heif_exact_info_fail
  StrCpy $R3 $5
  System::Call 'kernel32::GetFileInformationByHandle(p r8, p R4) i .r3'
  StrCmp $3 0 heif_exact_info_fail
  System::Call '*$R4(i .r3,i,i,i,i,i,i,i,i .r4,i .r5,i .r6,i,i)'
  IntOp $3 $3 & 0x410
  StrCmp $3 0 +2
    Goto heif_exact_info_fail
  StrCmp $6 1 +2
    Goto heif_exact_info_fail
  StrCmp $4 0 +2
    Goto heif_exact_info_fail
  StrCmp $5 $R3 +2
    Goto heif_exact_info_fail
  System::Free $R4
  System::Alloc 65536
  Pop $R5
  System::Alloc 65536
  Pop $R6
  StrCmp $R5 0 heif_exact_done
  StrCmp $R6 0 heif_exact_done
  StrCpy $R7 0
heif_exact_read:
  System::Call 'kernel32::ReadFile(p r7,p R5,i 65536,*i .r0,p 0)i .r3'
  StrCmp $3 0 heif_exact_done
  System::Call 'kernel32::ReadFile(p r8,p R6,i 65536,*i .r1,p 0)i .r3'
  StrCmp $3 0 heif_exact_done
  StrCmp $0 $1 +2
    Goto heif_exact_done
  StrCmp $0 0 heif_exact_eof
  IntOp $R7 $R7 + $0
  IntCmpU $R7 $R3 heif_exact_compare heif_exact_compare heif_exact_done
heif_exact_compare:
  System::Call 'ntdll::RtlCompareMemory(p R5,p R6,p r0)p .r3'
  StrCmp $3 $0 heif_exact_read heif_exact_done
heif_exact_eof:
  StrCmp $R7 $R3 +2
    Goto heif_exact_done
  StrCpy $R2 1
  Goto heif_exact_done
heif_exact_info_fail:
  System::Free $R4
heif_exact_done:
  StrCmp $R5 0 +2
    System::Free $R5
  StrCmp $R6 0 +2
    System::Free $R6
  StrCmp $7 -1 +2
    System::Call 'kernel32::CloseHandle(p r7)'
  StrCmp $8 -1 +2
    System::Call 'kernel32::CloseHandle(p r8)'
  Push $R2
FunctionEnd
