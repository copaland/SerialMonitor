# SerialMonitor

설치 없이 사용할 수 있는 Windows용 시리얼 모니터 프로그램  
Serial monitor program for Windows that can be used without installation  

ESP RainMaker QR 코드 표시가 가능하도록 UTF-8 모니터링이 가능합니다.  
UTF-8 monitoring is supported, enabling the display of ESP RainMaker QR codes.  

[Serial Monitor App Download](https://github.com/copaland/SerialMonitor/blob/main/app/target/SerialMonitor.exe)  

# 개발 방법 소개

## 1. Craft Anything 설치

[Craft Anything Webpage](https://getartcraft.com/apps/craft-anything)    
Download Launcher 클릭하여 다운로드

## 2. Launcher 실행

Craft Anything INSTALL  

Admin Box  
  - Do you want to allow this app to make changes to your device? Yes   
  - 이 앱이 기기를 변경하도록 허용하시겠습니까? 예    

버튼이 'OPEN' 으로 바뀌면 클릭하여 열기  

## 3. AI 연결

### 사용된 명령어:
Claude 코드 설치 (Windows, PowerShell):
```irm https://claude.ai/install.ps1 | iex```

Claude Code 설치 (Mac, 터미널):
```curl -fsSL https://claude.ai/install.sh | bash```

### AI 인증 (최소 $20 사용)  
Claude Code 로그인:
```claude auth login```

Windows에서 Claude를 찾을 수 없어 오류가 생길 때 로그인 (PowerShell):
```& "$HOME\.local\bin\claude.exe" auth login```  

주소가 생성되고 Cluade 가 열리면 승인을 눌러주면 코드가 생성되는데 코드를 복사하여 PowerShell에 붙여 넣기하rh 엔터키를 누릅니다.  
Login successful 메시지가 표시됩니다.    

창이 열리지 않을 때 Craft Anything 시작 (Windows, PowerShell, 각 줄 입력 후 Enter 키 누름):
```
$env:WGPU_BACKEND = "gl"  
& "C:\Program Files\Craft Anything\craft-anything.exe"  
```
### 연결이 잘 안될때

#### 방법 1: GUI(설정 창)로 직접 추가하기  

1. 키보드에서 Win + R 키를 눌러 실행 창을 엽니다.  
2. sysdm.cpl 을 입력하고 엔터를 누릅니다. (시스템 속성 창이 열립니다.)  
3. 상단의 [고급] 탭을 클릭한 뒤, 오른쪽 아래의 [환경 변수(N)...] 버튼을 누릅니다.  
4. 위쪽 '[사용자 이름]에 대한 사용자 변수' 목록에서 Path 항목을 찾아 선택하고 **[편집(E)...]**을 누릅니다.  
5. 오른쪽의 [새로 만들기(N)] 버튼을 누릅니다.  
6. 아래 경로를 그대로 복사해 붙여넣고 엔터를 누릅니다.    
C:\User\[\.local\bin
7. 열려 있는 모든 창에서 [확인] 버튼을 눌러 저장합니다.
8. 현재 열려 있는 터미널(CMD, PowerShell, VS Code 등)을 완전히 껐다가 다시 켭니다.

## 4. AI 연결 후 PC 재시작

## 5. ArtCraft 런처 실행

'OPEN' 클릭하여 Craft Anything 실행하고 
새 프로젝트 
  - 무엇을 만들까? 처음부터, 클린룸  
  - 원하는 것을 말하세요. (만들고 싶은 내용 작성)  

빌더 자동(Claude Code)  

저장할 폴더 선택 C:\Users\master\Documents\Craft Anything   

시작  버튼 클릭  
  - 분석, 만들기, 검사, 완성 순으로 진행됨  

## 6. RUST 설치

[RUST 다운로드](https://rust-lang.org/tools/install/)  
Download rustup-init.exe (x64)  
다운로드 받은 파일 실행하여 권장 설치  

### 링크:
[Craft Anything (공식 다운로드)](https://getartcraft.com/apps/craft-anything)      
[Claude Code 설정 페이지 (Anthropic)](https://code.claude.com/docs/en/setup)  
