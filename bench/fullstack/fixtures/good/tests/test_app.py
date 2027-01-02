import app


def test_private_pages_ask_for_login():
    assert app.app.test_client().get("/chamados").status_code == 302
