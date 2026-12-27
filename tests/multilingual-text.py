#!/usr/bin/env python3
"""Print multilingual text on black and white in an 80-column UTF-8 terminal."""

from unicodedata import east_asian_width

# Keep decomposed stress marks on Cyrillic letters. An offset of one column
# changes which vowel is stressed, even when the glyphs look sharp in isolation.
messages = [
    ("08:07", "Ready", "Build 108 passed in 3.52 s. Open ./docs/guide-v2.txt (92%)."),
    ("08:08", "Paris", "Déjà connecté. Le fichier « été.csv » a bien été enregistré."),
    ("08:09", "Köln", "Die Straße ist geöffnet. Nächster Zug nach Zürich um 14:30."),
    ("08:10", "Łódź", "Pociąg do Krakowa odjedzie z peronu 3 za pięć minut."),
    ("08:11", "Αθήνα", "Η λήψη ολοκληρώθηκε. Αποθηκεύτηκαν 128 αρχεία."),
    ("08:12", "Київ", "З'єднання встановлено. Завантажено 48 із 50 файлів."),
    ("08:13", "Москва", "Москва́ — большо́й го́род. Температура воздуха +18 °C."),
    ("08:14", "서울", "백업을 마쳤습니다. 파일 128개를 저장했습니다."),
    ("08:15", "北京", "网络连接已恢复，正在下载第 3 个文件。进度 87.5%。"),
    ("08:16", "臺北", "網路連線已恢復，正在下載第 3 個檔案。進度 87.5%。"),
    ("08:17", "東京", "警察からのお知らせです。大雨警報は午後 3 時に解除されました。"),
    ("08:18", "京都", "ひらがなの「ぼ」とカタカナの「ヴ」を一つずつ確認します。"),
    ("08:19", "Done", "0 errors, 1 warning. if (a[i] != 0) { n += size / 8; }"),
]

for colors in ("38;2;255;255;255;48;2;0;0;0", "38;2;0;0;0;48;2;255;255;255"):
    for i, (stamp, tag, message) in enumerate(messages):
        # Pad the wide tags to the same eight columns as the Latin tags.
        padding = 8 - sum(2 if east_asian_width(c) in "FW" else 1 for c in tag)
        style = ("0", "1", "3", "1;3")[i % 4]
        print(f"\033[0;{colors}m\033[K {stamp}  \033[1m{tag}\033[0;{colors}m"
              f"{' ' * padding}\033[{style};{colors}m{message}\033[0m")
