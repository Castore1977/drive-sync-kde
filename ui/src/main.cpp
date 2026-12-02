#include "DaemonClient.h"
#include "MainWindow.h"
#include <QApplication>

int main(int argc, char* argv[])
{
    QApplication app(argc, argv);
    app.setApplicationName("DriveSyncKDE");
    app.setQuitOnLastWindowClosed(false);

    DaemonClient client;
    MainWindow win(&client);
    // Avvio discreto nella tray icon (mostra la finestra al click o con --show)
    if (app.arguments().contains("--show")) {
        win.show();
    }

    return app.exec();
}
