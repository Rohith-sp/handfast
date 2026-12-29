"""A full-screen window with a coloured target in each corner and a text box.

It covers the whole screen, so test clicks cannot reach anything else. It
prints one line per event and closes by itself after 40 seconds. With
`--small TITLE` it is an ordinary small window instead, and with
`--form TITLE` a small window with ordinary controls.
"""

import sys

from PySide6.QtCore import QTimer, Qt
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QLineEdit,
    QPushButton,
    QSlider,
    QVBoxLayout,
    QWidget,
)

CORNERS = ["#ff0000", "#00ff00", "#0000ff", "#ffff00"]
SIZE = 24


def say(*words):
    print(*words, flush=True)


class Target(QWidget):
    def __init__(self, parent, number):
        super().__init__(parent)
        self.number = number
        self.setAttribute(Qt.WA_StyledBackground)
        self.setStyleSheet(f"background: {CORNERS[number]}")
        self.resize(SIZE, SIZE)

    def mousePressEvent(self, event):
        say("click", self.number)


class Box(QLineEdit):
    def keyPressEvent(self, event):
        if event.key() == Qt.Key_Shift:
            say("shift down")
        super().keyPressEvent(event)

    def keyReleaseEvent(self, event):
        if event.key() == Qt.Key_Shift:
            say("shift up")
        super().keyReleaseEvent(event)


class Window(QWidget):
    def __init__(self):
        super().__init__()
        self.setWindowTitle("handfast test window")
        self.setStyleSheet("background: #202020")
        self.targets = [Target(self, number) for number in range(4)]
        self.box = Box(self)
        self.box.setStyleSheet("background: #ff00ff; color: #ff00ff; border: 0")
        self.box.textChanged.connect(lambda text: say("text", text))

    def resizeEvent(self, event):
        right, bottom = self.width() - SIZE, self.height() - SIZE
        for target, (x, y) in zip(
            self.targets, [(0, 0), (right, 0), (0, bottom), (right, bottom)]
        ):
            target.move(x, y)
        self.box.setGeometry(self.width() // 2 - 200, self.height() // 2 - 20, 400, 40)

    def mousePressEvent(self, event):
        say("missed", event.position().x(), event.position().y())

    def wheelEvent(self, event):
        say("wheel", event.angleDelta().x(), event.angleDelta().y())


class Form(QWidget):
    def __init__(self):
        super().__init__()
        save = QPushButton("Save")
        save.clicked.connect(lambda: say("saved"))
        name = QLineEdit("abc")
        name.setAccessibleName("Name")
        name.textChanged.connect(lambda text: say("name", text))
        password = QLineEdit("secret")
        password.setEchoMode(QLineEdit.Password)
        password.setAccessibleName("Password")
        off = QPushButton("Off")
        off.setEnabled(False)
        slider = QSlider(Qt.Horizontal)
        slider.setAccessibleName("Volume")
        slider.setValue(30)
        hidden = QPushButton("Hidden")
        layout = QVBoxLayout(self)
        for control in [save, QCheckBox("Agree"), name, password, off, slider, hidden]:
            layout.addWidget(control)
        hidden.hide()


app = QApplication(sys.argv)
window = Form() if "--form" in sys.argv else Window()
if "--form" in sys.argv:
    window.setWindowTitle(sys.argv[-1])
    window.show()
elif "--small" in sys.argv:
    window.setWindowTitle(sys.argv[-1])
    window.resize(400, 300)
    window.show()
else:
    window.showFullScreen()
QTimer.singleShot(40_000, app.quit)
app.exec()
