INSERT INTO users (id, username, email, password, is_admin, is_active,
                   first_name, last_name, date_joined, last_login)
SELECT id, username, email, password, is_staff AND is_superuser, is_active,
       first_name, last_name, date_joined, last_login FROM legacy.accounts_user;
INSERT INTO profiles (id, user_id, nickname, avatar_key)
SELECT id, user_id, nickname, avatar_key FROM legacy.accounts_profile;
INSERT INTO games (id, created_at, status)
SELECT id, created_at, status FROM legacy.games_game;
INSERT INTO players (id, user_id, game_id, score, color)
SELECT id, user_id, game_id, score, color FROM legacy.games_player;
INSERT INTO rounds (id, game_id, number, type, status, winner_id, created_at, completed_at)
SELECT id, game_id, number, type, status, winner_id, created_at, completed_at FROM legacy.games_round;
INSERT INTO territories (id, game_id, name, slug, owner_id, score)
SELECT id, game_id, name, slug, owner_id, score FROM legacy.games_territory;
INSERT INTO neighbors (territory_id, neighbor_id)
SELECT from_territory_id, to_territory_id FROM legacy.games_territory_neighbors;
INSERT INTO capitals (id, territory_id, player_id, health)
SELECT id, territory_id, player_id, health FROM legacy.games_capital;
INSERT INTO categories (id, name)
SELECT id, name FROM legacy.questions_category;
INSERT INTO choice_questions (id, category_id, text)
SELECT id, category_id, text FROM legacy.questions_choicequestion;
INSERT INTO answer_options (id, question_id, text, is_correct)
SELECT id, question_id, text, is_correct FROM legacy.questions_answeroption;
INSERT INTO numeric_questions (id, category_id, text, correct_answer)
SELECT id, category_id, text, correct_answer FROM legacy.questions_numericquestion;
