; ISCC /DVersion=0.1.0 packaging\windows.iss
; Der gemeinsame Teil liegt in https://github.com/DcBexter/rust-bausteine, hier steht nur, was Twin Panel eigen ist.
; Auf dem eigenen Rechner vorher: git clone https://github.com/DcBexter/rust-bausteine .gemeinsam
#define Id "057D8EBC-D200-46FB-BDA7-67A49AE24919"
#define Name "Twin Panel"
#define Programm "twin-panel"

#include "..\.gemeinsam\installer\basis.iss"
