class App:
    def run(self):
        def inner():
            return 1
        return inner()

def main():
    App().run()
